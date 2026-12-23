//! Face and vertex normals.
//!
//! [`vertex_normals`] (also behind [`Mesh::vertex_normals`]) computes
//! angle-weighted normals (Thürmer & Wüthrich 1998): face normals come from
//! closed forms for triangles and quads (Newell for larger faces), and the
//! per-vertex pass walks the one-ring once, reusing each edge length for
//! the two corners it bounds and taking corner angles with a polynomial
//! `acos` accurate to 2e-8 rad. Each vertex is an independent gather, so
//! with the `rayon` feature it runs in parallel.
//!
//! [`NormalTopology`] caches the position-independent part (face corners in
//! SIMD-friendly blocks, grouped by vertex range) so that recomputing after a
//! positions change is one flat, vectorised, parallel pass. Use it when the
//! same mesh is re-normalised many times (deformation, animation, sculpting).

use super::util::fill;
use crate::attr::{AttrData, AttrDomain, NORMAL};
use crate::math::{cross, dot, normalize, sub, Point3, Vec3};
use crate::mesh::{Mesh, DEAD, NONE};

/// Unit face normals by face slot (zero for deleted or degenerate faces).
pub fn face_normals(mesh: &Mesh) -> Vec<Vec3> {
    face_normals_at(mesh, &mesh.pos)
}

/// [`face_normals`] with positions `pos` (one per vertex slot) in place of
/// the mesh's own.
fn face_normals_at(mesh: &Mesh, pos: &[Point3]) -> Vec<Vec3> {
    let mut out = vec![[0.0f32; 3]; mesh.f_he.len()];
    let he = &mesh.he;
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
            mesh.face_newell_at(pos, crate::FaceId(f as u32))
        };
        normalize(n)
    });
    out
}

/// Angle-weighted vertex normals by vertex slot (zero for isolated/deleted).
pub fn vertex_normals(mesh: &Mesh) -> Vec<Vec3> {
    vertex_normals_at(mesh, &mesh.pos)
}

/// [`vertex_normals`] with positions `pos` (one per vertex slot) in place
/// of the mesh's own: the same bits as `vertex_normals` of a mesh with
/// `mesh`'s topology and these positions.
pub(crate) fn vertex_normals_at(mesh: &Mesh, pos: &[Point3]) -> Vec<Vec3> {
    assert_eq!(pos.len(), mesh.pos.len(), "vertex_normals_at: one position per vertex slot");
    let nch = mesh.f_he.len().div_ceil(CHUNK_FACES).max(1);
    let nv = mesh.v_he.len();
    // When most faces reach across more vertices than a chunk owns (a
    // subdivided mesh: each face has an old vertex, edge points and a face
    // point from three separate ranges), nearly every corner would take the
    // stray path; gathering each vertex's one-ring is cheaper there. A few
    // far faces (a torus's wrap-around row) stay on the chunked kernel.
    if nch > 1 && face_spans(mesh, nv / nch).1 > 0.25 {
        return vertex_normals_gather(mesh, pos);
    }
    vertex_normals_chunked(mesh, pos, nch, None)
}

/// Vertex normals by a gather over each one-ring with the face normals
/// computed once: the same sums as [`ring_normal`], bit for bit.
fn vertex_normals_gather(mesh: &Mesh, pos: &[Point3]) -> Vec<Vec3> {
    let fnorm = face_normals_at(mesh, pos);
    let mut out = vec![[0.0f32; 3]; mesh.v_he.len()];
    fill(&mut out, |v| ring_normal_with(mesh, pos, &fnorm, v as u32));
    out
}

// ---------------------------------------------------------------------------
// Uncached kernel
// ---------------------------------------------------------------------------
//
// One pass over the faces in storage order, no index. The faces are cut into
// chunks; chunk `c` owns the vertex range starting at the first corner of
// its first face, up to where chunk `c + 1`'s range starts. A chunk walks its
// faces' half-edge loops into the same 8-face SIMD blocks the cached kernel
// uses, computes face normals and corner angles vectorised, and adds each
// corner's weighted normal
//
// * into its own range of the output (no other chunk writes there),
// * else into a private window over the vertices just above its range (in
//   meshes whose faces and vertices both run in rows, faces reach about one
//   row past their chunk's range),
// * else onto a list of stray contributions.
//
// Each chunk normalises its range except a prefix of the window's length,
// which the windows of the chunks below may reach. A second, short pass adds
// those windows and the strays to the prefixes and normalises them; a stray
// that lands past a prefix (meshes without that locality) has its vertex
// recomputed from scratch by a walk around its one-ring. The result does
// not depend on the thread count.

/// Faces per chunk of the uncached kernel.
const CHUNK_FACES: usize = 8192;
/// Blocks of each kind the half-edge walk fills before they are computed
/// (a tight walk loop overlaps its loads better than one interleaved with
/// the math).
const BATCH: usize = 16;

/// Corner contributions a chunk could not place in its range or window.
type Strays = Vec<(u32, Vec3)>;

/// Where a chunk adds corner contributions: vertex `lo + i` at `o[i]`, and
/// vertex `lo + o.len() + k` at `win[k]`.
struct Dest<'a> {
    lo: usize,
    o: &'a mut [Vec3],
    win: &'a mut [Vec3],
}

/// The first pass's output for one chunk.
struct ChunkOut {
    /// Window sums (only the used prefix of the window).
    win: Vec<Vec3>,
    /// Sorted by vertex.
    strays: Strays,
}

/// [`vertex_normals`] with `nch` chunks and the window length `kw` (`None`:
/// estimated from the mesh).
pub(crate) fn vertex_normals_chunked(
    mesh: &Mesh,
    pos: &[Point3],
    nch: usize,
    kw: Option<usize>,
) -> Vec<Vec3> {
    let nv = mesh.v_he.len();
    let nf = mesh.f_he.len();
    let mut out = vec![[0.0f32; 3]; nv];
    if nv == 0 {
        return out;
    }
    let fr = |c: usize| c * nf / nch;
    // Vertex ranges: from the first corner of the chunk's first live face,
    // made non-decreasing.
    let mut b = vec![0usize; nch + 1];
    for c in 1..nch {
        let first = mesh.f_he[fr(c)..fr(c + 1)]
            .iter()
            .find(|&&h| h != DEAD)
            .map_or(0, |&h| mesh.he[h as usize].from as usize);
        b[c] = first.clamp(b[c - 1], nv);
    }
    b[nch] = nv;
    let kw = kw.unwrap_or_else(|| window_len(mesh, nv / nch)).max(1);
    let pass1 = |scratch: &mut Vec<Vec3>, (c, o): (usize, &mut [Vec3])| -> ChunkOut {
        if scratch.len() < kw {
            scratch.resize(kw, [0.0; 3]);
        }
        let mut d = Dest {
            lo: b[c],
            o,
            win: &mut scratch[..kw],
        };
        let mut strays = Vec::new();
        let used = chunk(mesh, pos, fr(c), fr(c + 1), &mut d, &mut strays);
        let win = d.win[..used].to_vec();
        d.win[..used].fill([0.0; 3]);
        let p = kw.min(d.o.len());
        normalize_all(&mut d.o[p..]);
        strays.sort_by_key(|x| x.0);
        ChunkOut { win, strays }
    };
    #[cfg(feature = "rayon")]
    let outs: Vec<ChunkOut> = {
        use rayon::prelude::*;
        split_ranges(&mut out, &b)
            .into_par_iter()
            .map_init(Vec::new, pass1)
            .collect()
    };
    #[cfg(not(feature = "rayon"))]
    let outs: Vec<ChunkOut> = {
        let mut scratch = Vec::new();
        split_ranges(&mut out, &b)
            .into_iter()
            .map(|x| pass1(&mut scratch, x))
            .collect()
    };
    let pass2 = |(c, o): (usize, &mut [Vec3])| {
        let (lo, hi) = (b[c], b[c + 1]);
        let p = kw.min(o.len());
        // Windows start at or below `lo`, so they reach at most `kw` in.
        for s in (0..c).rev() {
            let w0 = b[s + 1];
            if w0 + kw <= lo {
                break;
            }
            let win = &outs[s].win;
            for v in lo.max(w0)..hi.min(w0 + win.len()) {
                add(&mut o[v - lo], win[v - w0]);
            }
        }
        let mut redo: Vec<u32> = Vec::new();
        for co in &outs {
            let st = &co.strays;
            let i0 = st.partition_point(|x| (x.0 as usize) < lo);
            let i1 = st.partition_point(|x| (x.0 as usize) < hi);
            for &(v, x) in &st[i0..i1] {
                match o[..p].get_mut(v as usize - lo) {
                    Some(a) => add(a, x),
                    None => redo.push(v),
                }
            }
        }
        normalize_all(&mut o[..p]);
        redo.sort_unstable();
        redo.dedup();
        for v in redo {
            o[v as usize - lo] = ring_normal(mesh, pos, v);
        }
    };
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        split_ranges(&mut out, &b).into_par_iter().for_each(pass2);
    }
    #[cfg(not(feature = "rayon"))]
    split_ranges(&mut out, &b).into_iter().for_each(pass2);
    out
}

/// `out` cut at the boundaries `b` (non-decreasing, `b[last] == out.len()`).
fn split_ranges<'a>(out: &'a mut [Vec3], b: &[usize]) -> Vec<(usize, &'a mut [Vec3])> {
    let mut v = Vec::with_capacity(b.len() - 1);
    let mut rest = out;
    for c in 0..b.len() - 1 {
        let (a, r) = rest.split_at_mut(b[c + 1] - b[c]);
        v.push((c, a));
        rest = r;
    }
    v
}

/// Window length: a quarter more than the largest vertex-index span of a
/// sample of faces (how far a face reaches past a chunk's range), clamped to
/// [256, `max`] (`max` at least 256).
fn window_len(mesh: &Mesh, max: usize) -> usize {
    let (span, _) = face_spans(mesh, usize::MAX);
    (span + span / 4 + 16).clamp(256, max.max(256))
}

/// Over a sample of up to 4096 faces: the largest vertex-index span of a
/// face, and the share of sampled faces whose span is over `far`.
fn face_spans(mesh: &Mesh, far: usize) -> (usize, f32) {
    let he = &mesh.he;
    let step = (mesh.f_he.len() / 4096).max(1);
    let mut span = 0usize;
    let (mut n, mut nfar) = (0usize, 0usize);
    for &h0 in mesh.f_he.iter().step_by(step) {
        if h0 == DEAD {
            continue;
        }
        let (mut mn, mut mx) = (u32::MAX, 0u32);
        let mut h = h0;
        loop {
            let x = he[h as usize];
            mn = mn.min(x.from);
            mx = mx.max(x.from);
            h = x.next;
            if h == h0 {
                break;
            }
        }
        let s = (mx - mn) as usize;
        span = span.max(s);
        n += 1;
        nfar += usize::from(s > far);
    }
    (span, nfar as f32 / n.max(1) as f32)
}

#[inline(always)]
fn add(a: &mut Vec3, x: Vec3) {
    a[0] += x[0];
    a[1] += x[1];
    a[2] += x[2];
}

/// Normalises every vector (zero for zero sums, like [`normalize`]),
/// branch-free.
fn normalize_all(o: &mut [Vec3]) {
    for a in o.iter_mut() {
        let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
        let s = if l > f32::MIN_POSITIVE * 16.0 && l.is_finite() {
            1.0 / l
        } else {
            0.0
        };
        *a = [a[0] * s, a[1] * s, a[2] * s];
    }
}

/// Faces `f0..f1` of one chunk into `d`; returns the window entries used.
fn chunk(
    mesh: &Mesh,
    pos: &[Point3],
    f0: usize,
    f1: usize,
    d: &mut Dest,
    strays: &mut Strays,
) -> usize {
    let mut w = [0.0f32; 3 * SLOTS];
    let mut used = 0usize;
    let mut ngons: Vec<u32> = Vec::new();
    let mut corners: Vec<u32> = Vec::new();
    let mut qb = [0u32; BATCH * SLOTS];
    let mut tb = [0u32; BATCH * SLOTS];
    let (mut qn, mut tn) = (0usize, 0usize);
    let mut f = f0;
    loop {
        walk(
            mesh,
            &mut f,
            f1,
            [&mut qb, &mut tb],
            [&mut qn, &mut tn],
            &mut ngons,
        );
        let last = f >= f1;
        if last {
            // Pad the partial blocks: padding lanes repeat lane 0's first
            // corner (zero area, so zero weights).
            for (bl, n) in [(&mut qb, &mut qn), (&mut tb, &mut tn)] {
                if *n % W != 0 {
                    let c = &mut bl[*n / W * SLOTS..];
                    for j in *n % W..W {
                        for i in 0..4 {
                            c[i * W + j] = c[0];
                        }
                    }
                    *n = n.next_multiple_of(W);
                }
            }
        }
        for k in 0..qn / W {
            let c: &[u32; SLOTS] = qb[k * SLOTS..(k + 1) * SLOTS].try_into().expect("block");
            quad_weights(pos, c, &mut w);
            let (u, miss) = scatter_quads::<true>(d, c, &w);
            used = used.max(u);
            if miss {
                push_strays(d, c, 4, &w, strays);
            }
        }
        for k in 0..tn / W {
            let c: &[u32; SLOTS] = tb[k * SLOTS..(k + 1) * SLOTS].try_into().expect("block");
            tri_weights(pos, c, &mut w);
            let (u, miss) = scatter_tris::<true>(d, c, &w);
            used = used.max(u);
            if miss {
                push_strays(d, c, 3, &w, strays);
            }
        }
        // Carry the partial blocks over to the next round.
        for (bl, n) in [(&mut qb, &mut qn), (&mut tb, &mut tn)] {
            if *n % W != 0 {
                let s = *n / W * SLOTS;
                bl.copy_within(s..s + SLOTS, 0);
            }
            *n %= W;
        }
        for &fc in &ngons {
            corners.clear();
            let h0 = mesh.f_he[fc as usize];
            let mut h = h0;
            loop {
                corners.push(mesh.he[h as usize].from);
                h = mesh.he[h as usize].next;
                if h == h0 {
                    break;
                }
            }
            ngon_weights(pos, &corners, |v, x| {
                if !place::<true>(d, v, x, &mut used) {
                    strays.push((v, x));
                }
            });
        }
        ngons.clear();
        if last {
            return used;
        }
    }
}

/// Walks faces from `*f` (up to `f1`) into the quad and triangle blocks
/// `bl` from entry `n[0]` / `n[1]` on, until either kind fills `BATCH`
/// blocks; n-gon face slots go to `ngons`.
#[inline(never)]
fn walk(
    mesh: &Mesh,
    f: &mut usize,
    f1: usize,
    bl: [&mut [u32; BATCH * SLOTS]; 2],
    n: [&mut usize; 2],
    ngons: &mut Vec<u32>,
) {
    let he = &mesh.he[..];
    let f_he = &mesh.f_he[..f1];
    let [qb, tb] = bl;
    let (mut q, mut t) = (*n[0], *n[1]);
    let mut i = *f;
    while i < f_he.len() && q < BATCH * W && t < BATCH * W {
        let h0 = f_he[i];
        i += 1;
        if h0 == DEAD {
            continue;
        }
        // All four corners from two levels of loads: the twin of a
        // half-edge (its pair neighbour) starts where the next one does.
        let x0 = he[h0 as usize];
        let x1 = he[x0.next as usize];
        let t1 = he[(x0.next ^ 1) as usize];
        let x3 = he[x0.prev as usize];
        if x1.next == x3.prev {
            let (s, j) = (q / W * SLOTS, q % W);
            qb[s + j] = x0.from;
            qb[s + W + j] = x1.from;
            qb[s + 2 * W + j] = t1.from;
            qb[s + 3 * W + j] = x3.from;
            q += 1;
        } else if x1.next == x0.prev {
            let (s, j) = (t / W * SLOTS, t % W);
            tb[s + j] = x0.from;
            tb[s + W + j] = x1.from;
            tb[s + 2 * W + j] = t1.from;
            t += 1;
        } else {
            ngons.push((i - 1) as u32);
        }
    }
    *f = i;
    *n[0] = q;
    *n[1] = t;
}

/// Adds `x` to vertex `v` in `d` if it is in the range or (with `WIN`) the
/// window (tracking the window entries used); false if it is in neither.
/// The cached kernel has no window and passes `WIN = false`, which drops
/// the second test from its scatter loops.
#[inline(always)]
fn place<const WIN: bool>(d: &mut Dest, v: u32, x: Vec3, used: &mut usize) -> bool {
    let i = (v as usize).wrapping_sub(d.lo);
    if let Some(a) = d.o.get_mut(i) {
        add(a, x);
        return true;
    }
    if !WIN {
        return false;
    }
    let k = i.wrapping_sub(d.o.len());
    if let Some(a) = d.win.get_mut(k) {
        *used = (*used).max(k + 1);
        add(a, x);
        return true;
    }
    false
}

/// Weighted normal of corner `i`, lane `j` of a block's weights.
#[inline(always)]
fn wget(w: &[f32; 3 * SLOTS], i: usize, j: usize) -> Vec3 {
    [
        w[3 * i * W + j],
        w[(3 * i + 1) * W + j],
        w[(3 * i + 2) * W + j],
    ]
}

/// Adds corners `0..K` of a block (all lanes; padding lanes add zero) to
/// `d`. Returns the window entries used and whether a corner fell outside
/// the range and the window (see [`push_strays`]).
#[inline(always)]
fn scatter<const K: usize, const WIN: bool>(
    d: &mut Dest,
    c: &[u32; SLOTS],
    w: &[f32; 3 * SLOTS],
) -> (usize, bool) {
    let mut d = Dest {
        lo: d.lo,
        o: &mut *d.o,
        win: &mut *d.win,
    };
    let (mut used, mut miss) = (0usize, false);
    for i in 0..K {
        for j in 0..W {
            miss |= !place::<WIN>(&mut d, c[i * W + j], wget(w, i, j), &mut used);
        }
    }
    (used, miss)
}

#[inline(never)]
fn scatter_tris<const WIN: bool>(
    d: &mut Dest,
    c: &[u32; SLOTS],
    w: &[f32; 3 * SLOTS],
) -> (usize, bool) {
    scatter::<3, WIN>(d, c, w)
}

/// [`scatter`] for quads. When the block is a strip (lane `j + 1` continues
/// lane `j` across its edge 2-3, as in row-ordered grids) the corners that
/// consecutive lanes share are summed first: 18 vertices instead of 32.
#[inline(never)]
fn scatter_quads<const WIN: bool>(
    d: &mut Dest,
    c: &[u32; SLOTS],
    w: &[f32; 3 * SLOTS],
) -> (usize, bool) {
    let mut strip = true;
    for j in 0..W - 1 {
        strip &= (c[3 * W + j] == c[j + 1]) & (c[2 * W + j] == c[W + j + 1]);
    }
    if !strip {
        return scatter::<4, WIN>(d, c, w);
    }
    let mut d = Dest {
        lo: d.lo,
        o: &mut *d.o,
        win: &mut *d.win,
    };
    let (mut used, mut miss) = (0usize, false);
    // Corners 0 and 3 run along one side of the strip, 1 and 2 the other.
    for (a, z) in [(0, 3), (1, 2)] {
        miss |= !place::<WIN>(&mut d, c[a * W], wget(w, a, 0), &mut used);
        for j in 1..W {
            let (p, q) = (wget(w, a, j), wget(w, z, j - 1));
            miss |= !place::<WIN>(
                &mut d,
                c[a * W + j],
                [p[0] + q[0], p[1] + q[1], p[2] + q[2]],
                &mut used,
            );
        }
        miss |= !place::<WIN>(&mut d, c[z * W + W - 1], wget(w, z, W - 1), &mut used);
    }
    (used, miss)
}

/// The corners of a block (corners `0..k`) outside `d`'s range and window,
/// as strays (after [`scatter`] placed the others).
#[cold]
#[inline(never)]
fn push_strays(d: &Dest, c: &[u32; SLOTS], k: usize, w: &[f32; 3 * SLOTS], strays: &mut Strays) {
    let end = d.o.len() + d.win.len();
    for i in 0..k {
        for j in 0..W {
            let v = c[i * W + j];
            if (v as usize).wrapping_sub(d.lo) >= end {
                strays.push((v, wget(w, i, j)));
            }
        }
    }
}

/// Weighted corner normals of an n-gon (scalar): Newell normal (relative to
/// the first corner, for precision on small faces) times corner angle,
/// passed to `f(vertex, weighted normal)`.
fn ngon_weights(pos: &[Vec3], c: &[u32], mut f: impl FnMut(u32, Vec3)) {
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
        let pv = pos[v as usize];
        let a = sub(pos[c[(i + 1) % c.len()] as usize], pv);
        let b = sub(pos[c[(i + c.len() - 1) % c.len()] as usize], pv);
        let x = cross(a, b);
        let ang = atan2_pos(dot(x, x).sqrt(), dot(a, b));
        f(v, [n[0] * ang, n[1] * ang, n[2] * ang]);
    }
}

/// Angle-weighted normal of vertex `v` from a walk around its one-ring,
/// with the face normals and corner angles of the block kernels.
fn ring_normal(mesh: &Mesh, pos: &[Point3], v: u32) -> Vec3 {
    ring_sum(mesh, pos, v, |f| {
        let he = &mesh.he;
        let p = |h: u32| pos[he[h as usize].from as usize];
        let s0 = mesh.f_he[f as usize];
        let s1 = he[s0 as usize].next;
        let s2 = he[s1 as usize].next;
        let s3 = he[s2 as usize].next;
        let n = if s3 == s0 {
            cross(sub(p(s1), p(s0)), sub(p(s2), p(s0)))
        } else if he[s3 as usize].next == s0 {
            cross(sub(p(s2), p(s0)), sub(p(s3), p(s1)))
        } else {
            mesh.face_newell_at(pos, crate::FaceId(f))
        };
        normalize(n)
    })
}

/// [`ring_normal`] with the unit face normals given ([`face_normals`]
/// computes them with the same formulas).
fn ring_normal_with(mesh: &Mesh, pos: &[Point3], fnorm: &[Vec3], v: u32) -> Vec3 {
    ring_sum(mesh, pos, v, |f| fnorm[f as usize])
}

/// The angle-weighted sum around `v`'s one-ring, normalised, with the unit
/// normal of face `f` from `face_n(f)`.
#[inline(always)]
fn ring_sum(mesh: &Mesh, pos: &[Point3], v: u32, face_n: impl Fn(u32) -> Vec3) -> Vec3 {
    let he = &mesh.he;
    let h0 = mesh.v_he[v as usize];
    if h0 >= DEAD {
        return [0.0; 3];
    }
    let p = |h: u32| pos[he[h as usize].from as usize];
    let mut acc = [0.0f32; 3];
    let mut h = h0;
    loop {
        let x = he[h as usize];
        if x.face != NONE {
            let n = face_n(x.face);
            let pv = pos[v as usize];
            let a = sub(p(h ^ 1), pv);
            let b = sub(p(x.prev), pv);
            let c = cross(a, b);
            let ang = atan2_pos(dot(c, c).sqrt(), dot(a, b));
            add(&mut acc, [n[0] * ang, n[1] * ang, n[2] * ang]);
        }
        h = he[(h ^ 1) as usize].next;
        if h == h0 {
            break;
        }
    }
    normalize(acc)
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
#[derive(Clone, Debug, PartialEq)]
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
                    let c = if j < blk.len() {
                        corners(blk[j] as usize)
                    } else {
                        [cv[s]; 4]
                    };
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
        assert!(
            cv.len() <= u32::MAX as usize && ngon_v.len() <= u32::MAX as usize,
            "mesh too large"
        );
        NormalTopology {
            counts: counts(mesh),
            part_len,
            part,
            cv,
            ngon_off,
            ngon_v,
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
        assert!(
            self.counts_match(mesh),
            "NormalTopology used with a different mesh topology"
        );
        debug_assert!(
            *self == NormalTopology::build(mesh, Some(self.part_len)),
            "stale NormalTopology"
        );
        assert_eq!(out.len(), mesh.v_he.len());
        let pos = &mesh.pos[..];
        if pos.is_empty() {
            return;
        }
        let run = |p: usize, o: &mut [Vec3]| self.partition(p, pos, o);
        #[cfg(feature = "rayon")]
        {
            use rayon::prelude::*;
            out.par_chunks_mut(self.part_len)
                .enumerate()
                .for_each(|(p, o)| run(p, o));
        }
        #[cfg(not(feature = "rayon"))]
        for (p, o) in out.chunks_mut(self.part_len).enumerate() {
            run(p, o);
        }
    }

    /// Normals of the vertices of partition `p` into `o`.
    fn partition(&self, p: usize, pos: &[Vec3], o: &mut [Vec3]) {
        let lo = p * self.part_len;
        let [b0, b1, b2, n0, n1] = self.part[p].map(|x| x as usize);
        o.fill([0.0; 3]);
        let mut w = [0.0f32; 3 * SLOTS];
        let mut q = [[[0.0f32; W]; 3]; 4];
        // Corners outside the partition are skipped (no window: `false`):
        // their faces are also listed by the partitions that own them.
        let mut d = Dest {
            lo,
            o: &mut *o,
            win: &mut [],
        };
        for b in b0..b2 {
            let c: &[u32; SLOTS] = self.cv[b * SLOTS..(b + 1) * SLOTS]
                .try_into()
                .expect("block");
            if b < b1 {
                gather(pos, c, 3, &mut q);
                tri_math_outlined(&q, &mut w);
                scatter_tris::<false>(&mut d, c, &w);
            } else {
                gather(pos, c, 4, &mut q);
                quad_math_outlined(&q, &mut w);
                scatter_quads::<false>(&mut d, c, &w);
            }
        }
        for k in n0..n1 {
            let c = &self.ngon_v[self.ngon_off[k] as usize..self.ngon_off[k + 1] as usize];
            ngon_weights(pos, c, |v, x| {
                if let Some(a) = o.get_mut((v as usize).wrapping_sub(lo)) {
                    add(a, x);
                }
            });
        }
        // Branch-free normalisation (zero for zero sums, like `normalize`).
        for a in o.iter_mut() {
            let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
            let s = if l > f32::MIN_POSITIVE * 16.0 && l.is_finite() {
                1.0 / l
            } else {
                0.0
            };
            *a = [a[0] * s, a[1] * s, a[2] * s];
        }
    }
}

fn counts(mesh: &Mesh) -> [usize; 3] {
    [mesh.v_he.len(), mesh.he.len(), mesh.f_he.len()]
}

/// Loads the positions of the first `k` corners of a block into `p`
/// (corner, axis, lane).
#[inline(always)]
fn gather(pos: &[Vec3], c: &[u32; SLOTS], k: usize, p: &mut [[L; 3]; 4]) {
    // Indices are valid by construction; the clamp (a select, not a branch)
    // lets the compiler drop the bounds checks.
    // (`checked_sub`, not `- 1`: that wraps for an empty slice in release
    // builds, and then the bounds checks stay.)
    let Some(last) = pos.len().checked_sub(1) else {
        return;
    };
    for (i, pi) in p.iter_mut().enumerate().take(k) {
        for j in 0..W {
            let q = pos[(c[i * W + j] as usize).min(last)];
            pi[0][j] = q[0];
            pi[1][j] = q[1];
            pi[2][j] = q[2];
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
        r[0][j] = madd(a[1][j], b[2][j], -(a[2][j] * b[1][j]));
        r[1][j] = madd(a[2][j], b[0][j], -(a[0][j] * b[2][j]));
        r[2][j] = madd(a[0][j], b[1][j], -(a[1][j] * b[0][j]));
    }
    r
}

#[inline(always)]
fn ldot(a: &[L; 3], b: &[L; 3]) -> L {
    let mut r = [0.0f32; W];
    for j in 0..W {
        r[j] = madd(a[2][j], b[2][j], madd(a[1][j], b[1][j], a[0][j] * b[0][j]));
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
        let s = if l > f32::MIN_POSITIVE * 16.0 && l.is_finite() {
            1.0 / l
        } else {
            0.0
        };
        for k in 0..3 {
            r[k][j] = m[k][j] * s;
        }
    }
    r
}

/// Corner angles `atan2(sqrt(s2), -d)` per lane: `s2` is the squared norm
/// of the cross product of the corner's edges, `d` their dot product (one
/// edge pointing into the corner, one out of it).
#[inline(always)]
fn langle(s2: &L, d: &L) -> L {
    let mut a = [0.0f32; W];
    for j in 0..W {
        a[j] = atan2_pos(s2[j].sqrt(), -d[j]);
    }
    a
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
/// `(3 * i + k) * W + j`).
#[inline(always)]
fn tri_math(p: &[[L; 3]; 4], w: &mut [f32; 3 * SLOTS]) {
    let e = [lsub(&p[1], &p[0]), lsub(&p[2], &p[1]), lsub(&p[0], &p[2])];
    let m = lcross(&e[0], &lsub(&p[2], &p[0]));
    let n = lunit(&m);
    // |e_prev x e_i| is twice the area at every corner.
    let l2 = ldot(&m, &m);
    for i in 0..3 {
        let d = ldot(&e[i], &e[(i + 2) % 3]);
        let a = langle(&l2, &d);
        put(w, &n, i, &a);
    }
}

/// Weighted normals of a block of W quads, laid out as in `tri_math`.
#[inline(always)]
fn quad_math(p: &[[L; 3]; 4], w: &mut [f32; 3 * SLOTS]) {
    let n = lunit(&lcross(&lsub(&p[2], &p[0]), &lsub(&p[3], &p[1])));
    let e = [
        lsub(&p[1], &p[0]),
        lsub(&p[2], &p[1]),
        lsub(&p[3], &p[2]),
        lsub(&p[0], &p[3]),
    ];
    for i in 0..4 {
        let ep = &e[(i + 3) & 3];
        let x = lcross(ep, &e[i]);
        let s2 = ldot(&x, &x);
        let d = ldot(&e[i], ep);
        let a = langle(&s2, &d);
        put(w, &n, i, &a);
    }
}

/// [`tri_math`] out of line, for the cached kernel, which gathers in its
/// own loop. On x86-64 (SSE2, 16 vector registers) the fused
/// [`tri_weights`] spills heavily and made the cached path 15-30% slower
/// on Zen 2 than this split; on aarch64 the two are about even.
#[inline(never)]
fn tri_math_outlined(p: &[[L; 3]; 4], w: &mut [f32; 3 * SLOTS]) {
    tri_math(p, w)
}

/// [`quad_math`] out of line (see [`tri_math_outlined`]).
#[inline(never)]
fn quad_math_outlined(p: &[[L; 3]; 4], w: &mut [f32; 3 * SLOTS]) {
    quad_math(p, w)
}

/// Gathers the corner positions of a block of triangles (vertex indices
/// `c`) and computes its weighted corner normals (see `tri_math`), for the
/// uncached kernel. Gather and math in one out-of-line function: the
/// positions go straight into vector registers instead of through a stack
/// buffer (measured slightly faster than the split of the cached kernel
/// there, on both Zen 2 and the M5).
#[inline(never)]
fn tri_weights(pos: &[Vec3], c: &[u32; SLOTS], w: &mut [f32; 3 * SLOTS]) {
    let mut p = [[[0.0f32; W]; 3]; 4];
    gather(pos, c, 3, &mut p);
    tri_math(&p, w);
}

/// [`tri_weights`] for quads.
#[inline(never)]
fn quad_weights(pos: &[Vec3], c: &[u32; SLOTS], w: &mut [f32; 3 * SLOTS]) {
    let mut p = [[[0.0f32; W]; 3]; 4];
    gather(pos, c, 4, &mut p);
    quad_math(&p, w);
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
                let (a, b) = (
                    [a[0] - c[0], a[1] - c[1], a[2] - c[2]],
                    [b[0] - c[0], b[1] - c[1], b[2] - c[2]],
                );
                let x = [
                    a[1] * b[2] - a[2] * b[1],
                    a[2] * b[0] - a[0] * b[2],
                    a[0] * b[1] - a[1] * b[0],
                ];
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
            let x = [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ];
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
            vec![12, 11, 10, 13],     // flipped neighbour
            vec![14, 15, 14, 16, 17], // repeated vertex
            vec![18, 19, 20],
            vec![18, 18, 19],                 // collapses to a degenerate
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
        // Vertices in random order: faces reach far outside their chunk's range.
        let g = Mesh::grid(40, 30, 3.0, 2.0);
        let mut r = Rng(17);
        let nv = g.v_he.len();
        let mut perm: Vec<u32> = (0..nv as u32).collect();
        for i in (1..nv).rev() {
            let j = ((r.next() + 1.0) * 0.5 * (i + 1) as f32) as usize % (i + 1);
            perm.swap(i, j);
        }
        let mut pos = vec![[0.0f32; 3]; nv];
        for v in 0..nv {
            let p = g.pos[v];
            pos[perm[v] as usize] = [p[0], p[1], 0.05 * (p[0] * 3.0).sin()];
        }
        let faces: Vec<Vec<u32>> = g
            .faces()
            .map(|f| g.face_vertices(f).map(|v| perm[v.index()]).collect())
            .collect();
        v.push(("shuffled grid", Mesh::from_polygons(&pos, &faces).unwrap()));
        // Tombstones and isolated vertices.
        let mut g = Mesh::grid(6, 6, 1.0, 1.0);
        jitter(&mut g, 0.01, 3);
        g.delete_face(FaceId::new(7), true).unwrap();
        g.delete_face(FaceId::new(20), false).unwrap();
        g.add_vertex([5.0, 5.0, 5.0]);
        v.push(("tombstones", g));
        // Degenerate geometry: a collapsed quad and a needle triangle.
        let pos = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
            [2.0, 0.0, 0.0],
            [2.0, 1e-7, 0.0],
            [1.0, 0.0, 0.0],
        ];
        v.push((
            "degenerate",
            Mesh::from_polygons(&pos, &[vec![0, 1, 2, 3], vec![1, 4, 5], vec![1, 6, 4]]).unwrap(),
        ));
        v
    }

    #[test]
    fn kernels_match_f64_reference() {
        for (name, m) in test_meshes() {
            m.validate().unwrap();
            let topo = NormalTopology::new(&m);
            let cached = topo.vertex_normals(&m);
            let (e1, n) = max_err(&m, &cached);
            let uncached = vertex_normals(&m);
            let (e2, _) = max_err(&m, &uncached);
            for v in 0..m.v_he.len() {
                if m.v_he[v] >= DEAD {
                    assert_eq!(uncached[v], [0.0; 3]);
                }
            }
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
            // Repeated calls and a clone give the same result.
            assert_eq!(topo.vertex_normals(&m), cached);
            assert_eq!(topo.clone().vertex_normals(&m), cached);
            // Many small partitions (faces spanning several of them).
            for r in [1, 3, 7] {
                let (e, _) = max_err(&m, &NormalTopology::build(&m, Some(r)).vertex_normals(&m));
                assert!(e < 2e-6, "{name}: {r} per partition: {e}");
            }
            // Uncached: many chunks, tiny windows (strays, one-ring recomputes).
            let nf = m.f_he.len();
            for nch in [2, 3, 7, nf.max(1)] {
                for kw in [Some(1), Some(4), None] {
                    let n = vertex_normals_chunked(&m, &m.pos, nch, kw);
                    let (e, _) = max_err(&m, &n);
                    assert!(e < 2e-6, "{name}: {nch} chunks, window {kw:?}: {e}");
                    for v in 0..m.v_he.len() {
                        if m.v_he[v] >= DEAD {
                            assert_eq!(n[v], [0.0; 3]);
                        }
                    }
                }
            }
        }
    }

    /// A mesh whose faces span far more vertices than a chunk owns takes the
    /// gather path, within the same error bound, equal to the one-ring
    /// recompute bit for bit, and close to the chunked kernel.
    #[test]
    fn scattered_vertex_order_gathers() {
        let g = Mesh::grid(120, 90, 3.0, 2.0);
        let nv = g.vertex_slots();
        // A fixed scramble of the vertex numbers (odd multiplier mod nv).
        let perm: Vec<u32> = (0..nv).map(|i| ((i * 7919 + 13) % nv) as u32).collect();
        let mut pos = vec![[0.0f32; 3]; nv];
        for (v, p) in g.positions().iter().enumerate() {
            let (x, y) = (p[0], p[1]);
            pos[perm[v] as usize] = [x, y, 0.2 * (x * 2.0).sin() * (y * 1.5).cos()];
        }
        let faces: Vec<Vec<u32>> = g
            .faces()
            .map(|f| g.face_vertices(f).map(|v| perm[v.index()]).collect())
            .collect();
        let m = Mesh::from_polygons(&pos, &faces).unwrap();
        let nch = m.f_he.len().div_ceil(CHUNK_FACES);
        assert!(
            nch > 1 && face_spans(&m, nv / nch).1 > 0.25,
            "takes the gather path"
        );
        let n = vertex_normals(&m);
        let (e, _) = max_err(&m, &n);
        assert!(e < 2e-6, "{e}");
        for v in 0..nv as u32 {
            assert_eq!(n[v as usize], ring_normal(&m, &m.pos, v));
        }
        let c = vertex_normals_chunked(&m, &m.pos, nch, None);
        let worst = (0..nv)
            .map(|v| 1.0 - dot(n[v], c[v]))
            .fold(0.0f32, f32::max);
        assert!(worst < 1e-6, "{worst}");
        // Ordered meshes, even with a wrap-around row, stay chunked.
        for m in [
            Mesh::grid(200, 100, 1.0, 1.0),
            Mesh::uv_sphere(1.0, 256, 128),
            Mesh::torus(1.0, 0.3, 256, 64),
        ] {
            let nch = m.f_he.len().div_ceil(CHUNK_FACES);
            assert!(nch > 1);
            assert!(face_spans(&m, m.v_he.len() / nch).1 < 0.05);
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
        assert!(vertex_normals(&m).is_empty());
        let mut m = Mesh::new();
        m.add_vertex([1.0, 2.0, 3.0]);
        assert_eq!(NormalTopology::new(&m).vertex_normals(&m), vec![[0.0; 3]]);
        assert_eq!(vertex_normals(&m), vec![[0.0; 3]]);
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
    /// hlab samples. `cargo test --release -p meshforge --lib normals_report
    /// -- --ignored --nocapture`.
    #[test]
    #[cfg(feature = "gltf")]
    #[ignore]
    fn normals_report() {
        let mut cases = vec![("uv_sphere 1024x512", Mesh::uv_sphere(1.0, 1024, 512))];
        let mut s = Mesh::uv_sphere(1.0, 512, 256);
        jitter(&mut s, 0.002, 5);
        cases.push(("noisy uv_sphere 512x256", s));
        #[cfg(feature = "gltf")]
        {
            // `HLAB_DIR` overrides the default sample location.
            let root = std::env::var_os("HLAB_DIR")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| {
                    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/hlab")
                });
            if let Ok(dirs) = std::fs::read_dir(&root) {
                let mut dirs: Vec<_> = dirs.filter_map(|d| d.ok()).map(|d| d.path()).collect();
                dirs.sort();
                for d in dirs {
                    if let Ok(b) = std::fs::read(d.join("hero.glb")) {
                        let scene = crate::io::gltf::import(&b).unwrap();
                        let name: &'static str = Box::leak(
                            format!("hlab {}", d.file_name().unwrap().to_string_lossy())
                                .into_boxed_str(),
                        );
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
                format!(
                    "max {:.2e} rad, max/cond {:.2e}, {} of {} > 1e-6",
                    s[0], s[1], s[2], s[3]
                )
            };
            eprintln!("{name}\n  cached:   {}", fmt(err_stats(&m, &a)));
            eprintln!("  uncached: {}", fmt(err_stats(&m, &vertex_normals(&m))));
            eprintln!("  core:     {}", fmt(err_stats(&m, &m.vertex_normals())));
            if let Some(dir) = &dump {
                // Compact first so vertex indices are dense.
                let mut c = m.clone();
                c.compact();
                let faces: Vec<Vec<u32>> = c
                    .faces()
                    .map(|f| c.face_vertices(f).map(|v| v.raw()).collect())
                    .collect();
                let pos: Vec<f32> = c.positions().iter().flatten().copied().collect();
                let j = serde_json::json!({ "name": name, "positions": pos, "faces": faces });
                let file = dir.join(format!("{}.json", name.replace(' ', "_")));
                std::fs::write(file, j.to_string()).unwrap();
            }
        }
    }
}
