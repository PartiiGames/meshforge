//! Constrained triangulation of one input triangle with the intersection
//! points and segments inserted into it.
//!
//! Points are inserted incrementally (walk to the containing triangle, split
//! it or the edge it lies on), constraints are inserted by Sloan's edge-flip
//! method (S. W. Sloan, "A fast algorithm for generating constrained Delaunay
//! triangulations", Computers & Structures 47, 1993). Every topological
//! decision uses the exact 2D orientation predicate, so the result is a valid
//! triangulation whatever the input. Delaunay flips (for triangle quality
//! only) use a floating-point in-circle test but are applied only to
//! quadrilaterals the exact predicate finds strictly convex, so they can never
//! break validity.

use super::exact::{cmp_coord, orient2d, HPoint, Proj};
use std::collections::VecDeque;

const NONE: u32 = u32::MAX;

/// Why a triangle could not be triangulated (only on invalid input, e.g. a
/// self-intersecting operand making two constraints cross).
#[derive(Debug)]
pub(crate) struct CdtError;

pub(crate) struct Cdt<'a> {
    pts: &'a [HPoint],
    pr: Proj,
    /// Local vertex -> global point id.
    verts: Vec<u32>,
    tri: Vec<[u32; 3]>,
    /// Neighbour across the edge opposite corner i.
    nbr: Vec<[u32; 3]>,
    /// Constrained flag per edge (opposite corner i).
    cons: Vec<[bool; 3]>,
    /// One triangle per local vertex.
    vt: Vec<u32>,
    /// Local alias of each local vertex (a point that coincides with another).
    alias: Vec<u32>,
    last: u32,
}

/// The result: triangles and constrained edges as global point ids.
pub(crate) struct CdtOut {
    pub tris: Vec<[u32; 3]>,
    pub cons: Vec<[u32; 2]>,
}

impl<'a> Cdt<'a> {
    /// Starts from the triangle `corners` (counter-clockwise in `pr`).
    pub(crate) fn new(pts: &'a [HPoint], pr: Proj, corners: [u32; 3]) -> Cdt<'a> {
        Cdt {
            pts,
            pr,
            verts: corners.to_vec(),
            tri: vec![[0, 1, 2]],
            nbr: vec![[NONE; 3]],
            cons: vec![[false; 3]],
            vt: vec![0, 0, 0],
            alias: vec![0, 1, 2],
            last: 0,
        }
    }

    #[inline]
    fn p(&self, v: u32) -> &HPoint {
        &self.pts[self.verts[v as usize] as usize]
    }
    #[inline]
    fn orient(&self, a: u32, b: u32, c: u32) -> i32 {
        orient2d(self.pr, self.p(a), self.p(b), self.p(c))
    }

    fn set_nbr(&mut self, t: u32, old: u32, new: u32) {
        if t == NONE {
            return;
        }
        for k in 0..3 {
            if self.nbr[t as usize][k] == old {
                self.nbr[t as usize][k] = new;
                return;
            }
        }
    }

    /// Index of corner `v` in triangle `t`.
    #[inline]
    fn idx(&self, t: u32, v: u32) -> usize {
        let tv = self.tri[t as usize];
        if tv[0] == v {
            0
        } else if tv[1] == v {
            1
        } else {
            2
        }
    }

    /// Finds the triangle containing local vertex `p`; returns it and the
    /// zero pattern of its edge tests.
    fn locate(&mut self, p: u32) -> Result<(u32, [bool; 3]), CdtError> {
        let mut t = self.last;
        let n = self.tri.len();
        let mut steps = 0usize;
        let mut rot = 0usize;
        'walk: while steps < 4 * n + 16 {
            steps += 1;
            rot = (rot + 1) % 3;
            let tv = self.tri[t as usize];
            let mut z = [false; 3];
            for kk in 0..3 {
                let k = (kk + rot) % 3;
                let o = self.orient(tv[(k + 1) % 3], tv[(k + 2) % 3], p);
                if o < 0 {
                    let nb = self.nbr[t as usize][k];
                    if nb == NONE {
                        break 'walk;
                    }
                    t = nb;
                    continue 'walk;
                }
                z[k] = o == 0;
            }
            self.last = t;
            return Ok((t, z));
        }
        // Fallback: scan.
        for t in 0..n as u32 {
            let tv = self.tri[t as usize];
            let o: [i32; 3] =
                std::array::from_fn(|k| self.orient(tv[(k + 1) % 3], tv[(k + 2) % 3], p));
            if o.iter().all(|&x| x >= 0) {
                self.last = t;
                return Ok((t, o.map(|x| x == 0)));
            }
        }
        Err(CdtError)
    }

    /// Inserts global point `g`; returns its local id (an existing vertex if
    /// the point coincides with one).
    pub(crate) fn insert_point(&mut self, g: u32) -> Result<u32, CdtError> {
        let p = self.verts.len() as u32;
        self.verts.push(g);
        self.alias.push(p);
        self.vt.push(NONE);
        let (t, z) = self.locate(p)?;
        let nz = z.iter().filter(|&&x| x).count();
        match nz {
            0 => self.split_tri(t, p),
            1 => {
                let k = z.iter().position(|&x| x).unwrap_or(0);
                self.split_edge(t, k, p)
            }
            _ => {
                // Coincides with the corner shared by the two zero edges.
                let k = (0..3).find(|&k| !z[k]).unwrap_or(0);
                let v = self.tri[t as usize][k];
                self.alias[p as usize] = v;
                self.vt[p as usize] = self.vt[v as usize];
                return Ok(v);
            }
        }
        Ok(p)
    }

    fn split_tri(&mut self, t: u32, p: u32) {
        let [a, b, c] = self.tri[t as usize];
        let [na, nb, nc] = self.nbr[t as usize];
        let [ca, cb, cc] = self.cons[t as usize];
        let t1 = self.tri.len() as u32;
        let t2 = t1 + 1;
        self.tri[t as usize] = [p, b, c];
        self.nbr[t as usize] = [na, t1, t2];
        self.cons[t as usize] = [ca, false, false];
        self.tri.push([a, p, c]);
        self.nbr.push([t, nb, t2]);
        self.cons.push([false, cb, false]);
        self.tri.push([a, b, p]);
        self.nbr.push([t, t1, nc]);
        self.cons.push([false, false, cc]);
        self.set_nbr(nb, t, t1);
        self.set_nbr(nc, t, t2);
        self.vt[a as usize] = t1;
        self.vt[b as usize] = t;
        self.vt[c as usize] = t;
        self.vt[p as usize] = t;
        self.legalize(vec![t, t1, t2], p);
    }

    /// Splits edge `k` (opposite corner k) of `t` at `p`.
    fn split_edge(&mut self, t: u32, k: usize, p: u32) {
        let tv = self.tri[t as usize];
        let (a, u, w) = (tv[k], tv[(k + 1) % 3], tv[(k + 2) % 3]);
        let tn = self.nbr[t as usize];
        let tc = self.cons[t as usize];
        let (s, n_u, n_w) = (tn[k], tn[(k + 1) % 3], tn[(k + 2) % 3]);
        let (c_uw, c_u, c_w) = (tc[k], tc[(k + 1) % 3], tc[(k + 2) % 3]);
        let t2 = self.tri.len() as u32;
        let s2 = if s != NONE { t2 + 1 } else { NONE };
        // t = [a, u, p], t2 = [a, p, w].
        self.tri[t as usize] = [a, u, p];
        self.nbr[t as usize] = [s2, t2, n_w];
        self.cons[t as usize] = [c_uw, false, c_w];
        self.tri.push([a, p, w]);
        self.nbr.push([s, n_u, t]);
        self.cons.push([c_uw, c_u, false]);
        self.set_nbr(n_u, t, t2);
        self.vt[a as usize] = t;
        self.vt[u as usize] = t;
        self.vt[w as usize] = t2;
        self.vt[p as usize] = t;
        let mut stack = vec![t, t2];
        if s != NONE {
            let sv = self.tri[s as usize];
            let ks = (0..3).find(|&i| sv[i] != u && sv[i] != w).unwrap_or(0);
            let b = sv[ks];
            let sn = self.nbr[s as usize];
            let sc = self.cons[s as usize];
            // In s, corner order is b, w, u (counter-clockwise).
            let (m_w, m_u) = (sn[(ks + 1) % 3], sn[(ks + 2) % 3]);
            let (c_mw, c_mu) = (sc[(ks + 1) % 3], sc[(ks + 2) % 3]);
            // s = [b, w, p], s2 = [b, p, u].
            self.tri[s as usize] = [b, w, p];
            self.nbr[s as usize] = [t2, s2, m_u];
            self.cons[s as usize] = [c_uw, false, c_mu];
            self.tri.push([b, p, u]);
            self.nbr.push([t, m_w, s]);
            self.cons.push([c_uw, c_mw, false]);
            self.set_nbr(m_w, s, s2);
            self.vt[b as usize] = s;
            stack.push(s);
            stack.push(s2);
        }
        self.legalize(stack, p);
    }

    /// Flips the edge opposite corner `k` of `t`. Returns the two triangles
    /// (both now contain the new diagonal).
    fn flip(&mut self, t: u32, k: usize) -> (u32, u32) {
        let tv = self.tri[t as usize];
        let (a, u, w) = (tv[k], tv[(k + 1) % 3], tv[(k + 2) % 3]);
        let tn = self.nbr[t as usize];
        let tc = self.cons[t as usize];
        let s = tn[k];
        let (n_u, n_w) = (tn[(k + 1) % 3], tn[(k + 2) % 3]);
        let (c_u, c_w) = (tc[(k + 1) % 3], tc[(k + 2) % 3]);
        let sv = self.tri[s as usize];
        let ks = (0..3).find(|&i| sv[i] != u && sv[i] != w).unwrap_or(0);
        let b = sv[ks];
        let sn = self.nbr[s as usize];
        let sc = self.cons[s as usize];
        // s = [b, w, u]: opposite w is (u, b), opposite u is (b, w).
        let (m_w, m_u) = (sn[(ks + 1) % 3], sn[(ks + 2) % 3]);
        let (c_mw, c_mu) = (sc[(ks + 1) % 3], sc[(ks + 2) % 3]);
        // t = [a, u, b], s = [a, b, w].
        self.tri[t as usize] = [a, u, b];
        self.nbr[t as usize] = [m_w, s, n_w];
        self.cons[t as usize] = [c_mw, false, c_w];
        self.tri[s as usize] = [a, b, w];
        self.nbr[s as usize] = [m_u, n_u, t];
        self.cons[s as usize] = [c_mu, c_u, false];
        self.set_nbr(m_w, s, t);
        self.set_nbr(n_u, t, s);
        self.vt[a as usize] = t;
        self.vt[u as usize] = t;
        self.vt[b as usize] = s;
        self.vt[w as usize] = s;
        (t, s)
    }

    /// True if the quad around the edge opposite corner `k` of `t` is
    /// strictly convex (so the edge can be flipped).
    fn convex(&self, t: u32, k: usize) -> bool {
        let s = self.nbr[t as usize][k];
        if s == NONE {
            return false;
        }
        let tv = self.tri[t as usize];
        let (a, u, w) = (tv[k], tv[(k + 1) % 3], tv[(k + 2) % 3]);
        let sv = self.tri[s as usize];
        let b = sv[(0..3).find(|&i| sv[i] != u && sv[i] != w).unwrap_or(0)];
        self.orient(a, u, b) > 0 && self.orient(a, b, w) > 0
    }

    /// Floating-point in-circle: true if the opposite vertex across edge `k`
    /// of `t` is clearly inside the circumcircle of `t`.
    fn should_flip(&self, t: u32, k: usize) -> bool {
        let s = self.nbr[t as usize][k];
        if s == NONE || self.cons[t as usize][k] {
            return false;
        }
        let tv = self.tri[t as usize];
        let (u, w) = (tv[(k + 1) % 3], tv[(k + 2) % 3]);
        let sv = self.tri[s as usize];
        let b = sv[(0..3).find(|&i| sv[i] != u && sv[i] != w).unwrap_or(0)];
        let (i, j) = (self.pr.i, self.pr.j);
        let q = |v: u32| {
            let p = self.p(v);
            [p.approx[i], p.approx[j]]
        };
        let (pa, pb, pc, pd) = (q(tv[0]), q(tv[1]), q(tv[2]), q(b));
        let adx = pa[0] - pd[0];
        let ady = pa[1] - pd[1];
        let bdx = pb[0] - pd[0];
        let bdy = pb[1] - pd[1];
        let cdx = pc[0] - pd[0];
        let cdy = pc[1] - pd[1];
        let al = adx * adx + ady * ady;
        let bl = bdx * bdx + bdy * bdy;
        let cl = cdx * cdx + cdy * cdy;
        let det = adx * (bdy * cl - bl * cdy) - ady * (bdx * cl - bl * cdx)
            + al * (bdx * cdy - bdy * cdx);
        let perm = (adx.abs() * (bdy.abs() * cl + bl * cdy.abs())
            + ady.abs() * (bdx.abs() * cl + bl * cdx.abs())
            + al * (bdx.abs() * cdy.abs() + bdy.abs() * cdx.abs()))
            * 1e-9;
        det > perm && self.convex(t, k)
    }

    /// Lawson flips around the new vertex `p`.
    fn legalize(&mut self, mut stack: Vec<u32>, p: u32) {
        let mut budget = 64 + 8 * stack.len();
        while let Some(t) = stack.pop() {
            if budget == 0 {
                return;
            }
            let k = self.idx(t, p);
            if self.tri[t as usize][k] != p {
                continue;
            }
            if self.should_flip(t, k) {
                budget -= 1;
                let (t1, t2) = self.flip(t, k);
                stack.push(t1);
                stack.push(t2);
            }
        }
    }

    /// Triangles around local vertex `a`, as (triangle, index of a).
    fn around(&self, a: u32, out: &mut Vec<(u32, usize)>) {
        out.clear();
        let t0 = self.vt[a as usize];
        if t0 == NONE {
            return;
        }
        let mut t = t0;
        // Counter-clockwise: across the edge (a, l), opposite r.
        loop {
            let i = self.idx(t, a);
            out.push((t, i));
            let nx = self.nbr[t as usize][(i + 1) % 3];
            if nx == NONE || nx == t0 || out.len() > self.tri.len() {
                if nx == t0 {
                    return;
                }
                break;
            }
            t = nx;
        }
        // Hit the boundary: go clockwise from the start.
        let mut t = t0;
        loop {
            let i = self.idx(t, a);
            let nx = self.nbr[t as usize][(i + 2) % 3];
            if nx == NONE || out.len() > self.tri.len() {
                return;
            }
            t = nx;
            let i = self.idx(t, a);
            out.push((t, i));
        }
    }

    /// Finds the edge (a, b): (triangle, index of the corner opposite it).
    fn find_edge(&self, a: u32, b: u32, buf: &mut Vec<(u32, usize)>) -> Option<(u32, usize)> {
        self.around(a, buf);
        for &(t, i) in buf.iter() {
            let tv = self.tri[t as usize];
            if tv[(i + 1) % 3] == b {
                return Some((t, (i + 2) % 3));
            }
            if tv[(i + 2) % 3] == b {
                return Some((t, (i + 1) % 3));
            }
        }
        None
    }

    fn mark(&mut self, t: u32, k: usize) {
        self.cons[t as usize][k] = true;
        let s = self.nbr[t as usize][k];
        if s != NONE {
            let tv = self.tri[t as usize];
            let (u, w) = (tv[(k + 1) % 3], tv[(k + 2) % 3]);
            let sv = self.tri[s as usize];
            let ks = (0..3).find(|&i| sv[i] != u && sv[i] != w).unwrap_or(0);
            self.cons[s as usize][ks] = true;
        }
    }

    /// True if `r` (collinear with a and b) lies strictly between them.
    fn between(&self, a: u32, b: u32, r: u32) -> bool {
        let (pa, pb, pr) = (self.p(a), self.p(b), self.p(r));
        for k in [self.pr.i, self.pr.j] {
            let ab = cmp_coord(pa, pb, k);
            if ab == std::cmp::Ordering::Equal {
                continue;
            }
            return cmp_coord(pa, pr, k) == ab && cmp_coord(pr, pb, k) == ab;
        }
        false
    }

    /// Inserts the constraint between local vertices `a0` and `b0`.
    pub(crate) fn insert_constraint(&mut self, a0: u32, b0: u32) -> Result<(), CdtError> {
        let mut work = vec![(self.alias[a0 as usize], self.alias[b0 as usize])];
        let mut buf = Vec::new();
        let mut guard = 0usize;
        while let Some((a, b)) = work.pop() {
            guard += 1;
            if guard > 16 * self.verts.len() + 64 {
                return Err(CdtError);
            }
            if a == b {
                continue;
            }
            if let Some((t, k)) = self.find_edge(a, b, &mut buf) {
                self.mark(t, k);
                continue;
            }
            // The triangle around a whose wedge contains direction ab.
            self.around(a, &mut buf);
            let mut start = None;
            let mut split = None;
            for &(t, i) in buf.iter() {
                let tv = self.tri[t as usize];
                let (r, l) = (tv[(i + 1) % 3], tv[(i + 2) % 3]);
                let or = self.orient(a, b, r);
                let ol = self.orient(a, b, l);
                // b is left of a->r and right of a->l: or < 0 is r right of ab.
                if or == 0 && self.between(a, b, r) {
                    split = Some(r);
                    break;
                }
                if ol == 0 && self.between(a, b, l) {
                    split = Some(l);
                    break;
                }
                if or < 0 && ol > 0 {
                    start = Some((t, i, r, l));
                    break;
                }
            }
            if let Some(w) = split {
                work.push((w, b));
                work.push((a, w));
                continue;
            }
            let (mut t, i, mut rr, mut ll) = start.ok_or(CdtError)?;
            // March to b, collecting crossed edges as (right, left) pairs.
            let mut crossed: VecDeque<(u32, u32)> = VecDeque::new();
            let mut k = i;
            let mut hit_vertex = None;
            loop {
                if self.cons[t as usize][k] {
                    return Err(CdtError);
                }
                crossed.push_back((rr, ll));
                let s = self.nbr[t as usize][k];
                if s == NONE {
                    return Err(CdtError);
                }
                let sv = self.tri[s as usize];
                let ks = (0..3)
                    .find(|&j| sv[j] != rr && sv[j] != ll)
                    .ok_or(CdtError)?;
                let w = sv[ks];
                if w == b {
                    break;
                }
                let ow = self.orient(a, b, w);
                if ow == 0 {
                    hit_vertex = Some(w);
                    break;
                }
                t = s;
                if ow > 0 {
                    // Exit through (rr, w): opposite ll.
                    k = self.idx(s, ll);
                    ll = w;
                } else {
                    k = self.idx(s, rr);
                    rr = w;
                }
                if crossed.len() > self.tri.len() {
                    return Err(CdtError);
                }
            }
            let target = match hit_vertex {
                Some(w) => {
                    work.push((w, b));
                    w
                }
                None => b,
            };
            // Sloan: flip crossing edges until none is left.
            let mut iters = 0usize;
            let limit = 64 + 16 * crossed.len() * crossed.len();
            while let Some((x, y)) = crossed.pop_front() {
                iters += 1;
                if iters > limit {
                    return Err(CdtError);
                }
                let Some((t, k)) = self.find_edge(x, y, &mut buf) else {
                    continue;
                };
                if self.cons[t as usize][k] {
                    return Err(CdtError);
                }
                if !self.convex(t, k) {
                    crossed.push_back((x, y));
                    continue;
                }
                let (t1, _) = self.flip(t, k);
                // New diagonal: the two corners of t1 that are not x or y... it
                // joins the old opposite corners.
                let tv = self.tri[t1 as usize];
                let (p, q) = (tv[0], tv[2]);
                let (op, oq) = (self.orient(a, target, p), self.orient(a, target, q));
                if p != a && q != a && p != target && q != target && op * oq < 0 {
                    crossed.push_back((p, q));
                }
            }
            match self.find_edge(a, target, &mut buf) {
                Some((t, k)) => self.mark(t, k),
                None => return Err(CdtError),
            }
        }
        Ok(())
    }

    /// A final pass of quality flips over all unconstrained edges.
    fn delaunay_pass(&mut self) {
        let n = self.tri.len();
        let mut budget = 16 * n + 64;
        let mut stack: Vec<(u32, usize)> = (0..n as u32)
            .flat_map(|t| (0..3).map(move |k| (t, k)))
            .collect();
        while let Some((t, k)) = stack.pop() {
            if budget == 0 {
                return;
            }
            if self.should_flip(t, k) {
                budget -= 1;
                let (t1, t2) = self.flip(t, k);
                for k in 0..3 {
                    stack.push((t1, k));
                    stack.push((t2, k));
                }
            }
        }
    }

    pub(crate) fn finish(mut self, delaunay: bool) -> CdtOut {
        if delaunay {
            self.delaunay_pass();
        }
        let g = |v: u32| self.verts[v as usize];
        let tris = self.tri.iter().map(|t| t.map(g)).collect();
        let mut cons = Vec::new();
        for (t, tv) in self.tri.iter().enumerate() {
            for k in 0..3 {
                if self.cons[t][k] {
                    let (u, w) = (tv[(k + 1) % 3], tv[(k + 2) % 3]);
                    let s = self.nbr[t][k];
                    // Report each edge once.
                    if s == NONE || (t as u32) < s {
                        cons.push([g(u), g(w)]);
                    }
                }
            }
        }
        CdtOut { tris, cons }
    }

    /// Local id of an inserted global point, through aliases.
    pub(crate) fn local_alias(&self, l: u32) -> u32 {
        self.alias[l as usize]
    }
}
