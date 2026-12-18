//! Untangling a cloth that has passed through itself: [`ClothSim::untangle`]
//! and [`untangle`] (any triangle surface).
//!
//! A drape can leave the cloth crossing itself where it creased (a fold one
//! to three edges across, which self-collision's ring exclusion does not
//! see) or where two layers were pushed through each other. The step runs
//! after the drape, in rounds, each one:
//!
//! 1. **Scan.** The crossing triangle pairs ([`crossings_triangles_capped`],
//!    neighbours across a shared vertex included). None left: done.
//! 2. **Region.** The corners of the crossing triangles, grown by more
//!    rings of neighbours each time a round leaves no fewer crossings than
//!    the best so far (up to [`UntangleOptions::max_grow`]).
//! 3. **Separate.** Each edge that passes through a triangle of its pair is
//!    pulled back: its end nearer the triangle's plane goes to the other
//!    side, half a clearance past it, and the triangle moves the other way
//!    by half the depth (the minimum-depth choice of which side to restore;
//!    a local stand-in for the contour gradient of Volino and
//!    Magnenat-Thalmann, "Resolving Surface Collisions through
//!    Intersection Contour Minimization", SIGGRAPH 2006). The moves are
//!    averaged per vertex, so the order of the pairs does not matter.
//! 4. **Smooth.** Each region vertex moves halfway to the mean of its
//!    neighbours ([`UntangleOptions::smooth`] passes): a crumpled crease
//!    opens. A boundary vertex (hem, cuff) is smoothed along the boundary
//!    only, so an open edge is not pulled in.
//! 5. **Restore.** The edges touching the region go back towards their
//!    rest lengths, moving only region vertices
//!    ([`UntangleOptions::restore`] passes), then every region vertex inside
//!    a collider is pushed out to the clearance.
//!
//! The step keeps the best round: if the last round leaves more crossings
//! than an earlier one (or a scan stops at its cap), the positions go back
//! to that round's, so the step never leaves more crossings than it found.
//!
//! Pinned vertices never move; vertices outside the region never move.
//! One capped scan per round plus one to count what is left
//! ([`UntangleOptions::tests_per_triangle`] pair tests per triangle; a scan
//! that stops there ends the step, and its count is a lower bound).
//!
//! **Determinism.** Single-threaded, in vertex and pair order, `f32`
//! arithmetic with `sqrt` only (and the crossing scan's `f64`
//! predicates): the same bits on every platform and thread count.

// `!(x > 0.0)` also rejects NaN, on purpose.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

use std::borrow::Borrow;

use super::crossings::{p64, segment_pierces, P};
use super::{crossings_triangles_capped, ClothCollider, ClothError, ClothSim};
use crate::math::{add, cross, dot, length, scale, sub, Point3};
use crate::mesh::Mesh;

/// Settings of the untangle step ([`ClothSim::untangle`], [`untangle`]).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct UntangleOptions {
    /// Most rounds (default 40; 0..=1000). Each round scans once.
    pub max_rounds: u32,
    /// Smoothing passes per round (default 4; 0..=64).
    pub smooth: u32,
    /// Passes back towards the rest lengths per round (default 8; 0..=64).
    pub restore: u32,
    /// Pull each piercing edge back through its triangle (default true).
    pub separate: bool,
    /// Most extra rings the region grows by when rounds stall (default 4;
    /// 0..=16).
    pub max_grow: u32,
    /// Most triangle-pair tests per triangle in one scan (default 64; at
    /// least 1).
    pub tests_per_triangle: u64,
    /// How far outside a collider, and past a triangle's plane, a moved
    /// vertex goes (m; default 0: the cloth's `thickness` in
    /// [`ClothSim::untangle`], 1 mm in [`untangle`]).
    pub clearance: f32,
}

impl Default for UntangleOptions {
    fn default() -> Self {
        UntangleOptions {
            max_rounds: 40,
            smooth: 4,
            restore: 8,
            separate: true,
            max_grow: 4,
            tests_per_triangle: 64,
            clearance: 0.0,
        }
    }
}

impl UntangleOptions {
    /// Checks every field's range; a bad one is
    /// [`ClothError::BadOption`]`(field, why)`.
    pub fn validate(&self) -> Result<(), ClothError> {
        let bad = |k: &'static str, why: String| Err(ClothError::BadOption(k, why));
        if self.max_rounds > 1000 {
            return bad("max_rounds", format!("must be in 0..=1000, got {}", self.max_rounds));
        }
        if self.smooth > 64 {
            return bad("smooth", format!("must be in 0..=64, got {}", self.smooth));
        }
        if self.restore > 64 {
            return bad("restore", format!("must be in 0..=64, got {}", self.restore));
        }
        if self.max_grow > 16 {
            return bad("max_grow", format!("must be in 0..=16, got {}", self.max_grow));
        }
        if self.tests_per_triangle == 0 {
            return bad("tests_per_triangle", "must be at least 1".into());
        }
        if !(self.clearance >= 0.0 && self.clearance <= 1.0) {
            return bad("clearance", format!("must be in [0, 1] m, got {}", self.clearance));
        }
        Ok(())
    }
}

/// What the untangle step found and left.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct UntangleReport {
    /// Crossing triangle pairs before (a lower bound unless
    /// `before_complete`).
    pub before: usize,
    /// Whether the first scan finished.
    pub before_complete: bool,
    /// Crossing triangle pairs left (a lower bound unless `complete`).
    pub after: usize,
    /// Whether the last scan finished.
    pub complete: bool,
    /// Rounds run.
    pub rounds: u32,
    /// Vertices moved.
    pub moved: usize,
    /// The farthest any vertex moved (m).
    pub max_move: f32,
}

/// Most crossing pairs one round works on (all are counted).
const KEEP: usize = 1 << 14;

/// Untangles `positions` over the triangles `tris` (see the module notes),
/// holding the vertices in `pinned`, with the edge lengths of `rest` (by
/// vertex slot; `None`: the current lengths) as the rest lengths, and
/// `colliders` pushed out of. Indices out of range, or a `rest` of another
/// length, are refused (`BadOption("tris" | "pinned" | "rest", ...)`).
pub fn untangle<C: Borrow<ClothCollider>>(
    positions: &mut [Point3],
    tris: &[[u32; 3]],
    pinned: &[u32],
    rest: Option<&[Point3]>,
    colliders: &[C],
    opts: &UntangleOptions,
) -> Result<UntangleReport, ClothError> {
    opts.validate()?;
    let n = positions.len();
    if let Some(r) = rest {
        if r.len() != n {
            return Err(ClothError::BadOption("rest", format!("has {} positions; there are {n}", r.len())));
        }
    }
    if let Some(t) = tris.iter().find(|t| t.iter().any(|&v| v as usize >= n)) {
        return Err(ClothError::BadOption("tris", format!("triangle {t:?} has a vertex out of range ({n} positions)")));
    }
    let mut fixed = vec![false; n];
    for &p in pinned {
        if p as usize >= n {
            return Err(ClothError::BadOption("pinned", format!("vertex {p} is out of range ({n} positions)")));
        }
        fixed[p as usize] = true;
    }
    let mut edges: Vec<(u32, u32, f32)> = Vec::new();
    for t in tris {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            if a != b {
                edges.push((a.min(b), a.max(b), 0.0));
            }
        }
    }
    edges.sort_unstable_by_key(|p| (p.0, p.1));
    edges.dedup_by(|p, q| p.0 == q.0 && p.1 == q.1);
    let r: &[Point3] = rest.unwrap_or(positions);
    for e in &mut edges {
        e.2 = length(sub(r[e.1 as usize], r[e.0 as usize]));
    }
    let clear = if opts.clearance > 0.0 { opts.clearance } else { 0.001 };
    let (rep, _) = run(positions, tris, &fixed, &edges, colliders, clear, opts);
    Ok(rep)
}

impl ClothSim {
    /// Untangles the cloth where it has passed through itself (see
    /// [`untangle`](super::untangle) and the module notes of
    /// `ops::cloth::untangle`): the crossing regions are pulled apart,
    /// smoothed and drawn back towards their rest lengths, then pushed out
    /// of `colliders` to the clearance (the cloth's `thickness` unless
    /// [`UntangleOptions::clearance`] is set). `mesh` is the one the
    /// simulation was built from (its faces, fanned into triangles as the
    /// simulation does). Pins never move. The moved vertices stop (their
    /// velocity is zeroed) and self-collision starts afresh (its sides are
    /// taken again at the next step), so a simulation stepped on holds the
    /// untangled cloth apart. A mesh with another vertex count is refused
    /// (`BadOption("mesh", ...)`).
    pub fn untangle<C: Borrow<ClothCollider>>(
        &mut self,
        mesh: &Mesh,
        colliders: &[C],
        opts: &UntangleOptions,
    ) -> Result<UntangleReport, ClothError> {
        opts.validate()?;
        if mesh.vertex_slots() != self.x.len() {
            return Err(ClothError::BadOption(
                "mesh",
                format!("has {} vertex slots; the cloth has {}", mesh.vertex_slots(), self.x.len()),
            ));
        }
        let mut tris: Vec<[u32; 3]> = Vec::with_capacity(mesh.num_faces() * 2);
        let mut loop_v: Vec<u32> = Vec::new();
        for f in mesh.faces() {
            loop_v.clear();
            loop_v.extend(mesh.face_vertices(f).map(|v| v.raw()));
            for k in 1..loop_v.len().saturating_sub(1) {
                tris.push([loop_v[0], loop_v[k], loop_v[k + 1]]);
            }
        }
        self.untangle_triangles(&tris, colliders, opts)
    }

    /// [`ClothSim::untangle`] over the triangles `tris` (vertex slots; the
    /// cloth's faces, triangulated any way). A vertex out of range is
    /// refused (`BadOption("tris", ...)`).
    pub fn untangle_triangles<C: Borrow<ClothCollider>>(
        &mut self,
        tris: &[[u32; 3]],
        colliders: &[C],
        opts: &UntangleOptions,
    ) -> Result<UntangleReport, ClothError> {
        opts.validate()?;
        let n = self.x.len();
        if let Some(t) = tris.iter().find(|t| t.iter().any(|&v| v as usize >= n)) {
            return Err(ClothError::BadOption("tris", format!("triangle {t:?} has a vertex out of range ({n} vertex slots)")));
        }
        let fixed: Vec<bool> = self.w.iter().map(|&w| !(w > 0.0)).collect();
        let clear = if opts.clearance > 0.0 { opts.clearance } else { self.opts.thickness.max(1e-4) };
        let (rep, moved) = run(&mut self.x, tris, &fixed, &self.edges, colliders, clear, opts);
        if rep.moved > 0 {
            for (i, &m) in moved.iter().enumerate() {
                if m {
                    self.v[i] = [0.0; 3];
                    self.prev[i] = self.x[i];
                }
            }
            if let Some(sc) = &mut self.selfc {
                sc.forget();
            }
        }
        Ok(rep)
    }
}

/// Neighbour lists (CSR) by vertex slot.
struct Adj {
    start: Vec<u32>,
    list: Vec<u32>,
}

impl Adj {
    fn new(n: usize, pairs: &[(u32, u32)]) -> Adj {
        let mut start = vec![0u32; n + 1];
        for &(a, b) in pairs {
            start[a as usize + 1] += 1;
            start[b as usize + 1] += 1;
        }
        for i in 0..n {
            start[i + 1] += start[i];
        }
        let mut list = vec![0u32; start[n] as usize];
        let mut fill = start.clone();
        for &(a, b) in pairs {
            list[fill[a as usize] as usize] = b;
            fill[a as usize] += 1;
            list[fill[b as usize] as usize] = a;
            fill[b as usize] += 1;
        }
        Adj { start, list }
    }
    fn of(&self, v: usize) -> &[u32] {
        &self.list[self.start[v] as usize..self.start[v + 1] as usize]
    }
}

/// The untangle rounds on `x`. `edges`: (a, b, rest length). Returns the
/// report and which vertices moved.
fn run<C: Borrow<ClothCollider>>(
    x: &mut [Point3],
    tris: &[[u32; 3]],
    fixed: &[bool],
    edges: &[(u32, u32, f32)],
    cols: &[C],
    clear: f32,
    o: &UntangleOptions,
) -> (UntangleReport, Vec<bool>) {
    let n = x.len();
    let start = x.to_vec();
    let max_tests = o.tests_per_triangle.saturating_mul(tris.len() as u64);
    let scan = |x: &[Point3], keep: usize| crossings_triangles_capped(x, tris, max_tests, keep);
    let mut c = scan(x, KEEP);
    let mut rep = UntangleReport {
        before: c.count,
        before_complete: c.complete,
        after: c.count,
        complete: c.complete,
        ..UntangleReport::default()
    };
    if c.count == 0 || !c.complete || o.max_rounds == 0 {
        return (rep, vec![false; n]);
    }
    // Mesh edges (each once) and the boundary (edges of one triangle).
    let mut es: Vec<(u32, u32)> = tris
        .iter()
        .flat_map(|t| (0..3).map(move |k| (t[k].min(t[(k + 1) % 3]), t[k].max(t[(k + 1) % 3]))))
        .filter(|e| e.0 != e.1)
        .collect();
    es.sort_unstable();
    let mut uniq: Vec<(u32, u32)> = Vec::with_capacity(es.len());
    let mut bnd: Vec<(u32, u32)> = Vec::new();
    let mut i = 0;
    while i < es.len() {
        let mut j = i;
        while j < es.len() && es[j] == es[i] {
            j += 1;
        }
        uniq.push(es[i]);
        if j - i == 1 {
            bnd.push(es[i]);
        }
        i = j;
    }
    drop(es);
    let adj = Adj::new(n, &uniq);
    let badj = Adj::new(n, &bnd);
    let mut boundary = vec![false; n];
    for &(a, b) in &bnd {
        boundary[a as usize] = true;
        boundary[b as usize] = true;
    }
    drop((uniq, bnd));
    let mut best = c.count;
    let mut best_x = x.to_vec();
    let mut grow = 0u32;
    let mut inr = vec![false; n];
    let mut region: Vec<u32> = Vec::new();
    let mut acc: Vec<([f32; 3], u32)> = vec![([0.0; 3], 0); n];
    while rep.rounds < o.max_rounds {
        rep.rounds += 1;
        // The region: the crossing triangles' corners, grown by `grow` rings.
        for &v in &region {
            inr[v as usize] = false;
        }
        region.clear();
        for p in &c.pairs {
            for &t in p {
                for &v in &tris[t as usize] {
                    if !inr[v as usize] {
                        inr[v as usize] = true;
                        region.push(v);
                    }
                }
            }
        }
        let mut lo = 0;
        for _ in 0..grow {
            let hi = region.len();
            for k in lo..hi {
                let v = region[k] as usize;
                for &u in adj.of(v) {
                    if !inr[u as usize] {
                        inr[u as usize] = true;
                        region.push(u);
                    }
                }
            }
            lo = hi;
        }
        region.sort_unstable();
        if o.separate {
            separate(x, tris, fixed, &c.pairs, clear, &mut acc);
        }
        for _ in 0..o.smooth {
            for &v in &region {
                let v = v as usize;
                if fixed[v] {
                    continue;
                }
                let nb = if boundary[v] { badj.of(v) } else { adj.of(v) };
                if nb.is_empty() {
                    continue;
                }
                let mut m = [0.0f32; 3];
                for &u in nb {
                    m = add(m, x[u as usize]);
                }
                let m = scale(m, 1.0 / nb.len() as f32);
                x[v] = add(x[v], scale(sub(m, x[v]), 0.5));
            }
        }
        for _ in 0..o.restore {
            for &(a, b, l) in edges {
                let (a, b) = (a as usize, b as usize);
                if !(inr[a] || inr[b]) {
                    continue;
                }
                // Only region vertices move: the region's border edges
                // are drawn back too, from the inside.
                let (wa, wb) = ((inr[a] && !fixed[a]) as u32 as f32, (inr[b] && !fixed[b]) as u32 as f32);
                if wa + wb == 0.0 {
                    continue;
                }
                let d = sub(x[b], x[a]);
                let len = length(d);
                if !(len > 1e-12) {
                    continue;
                }
                let k = (len - l) / len / (wa + wb);
                x[a] = add(x[a], scale(d, wa * k));
                x[b] = sub(x[b], scale(d, wb * k));
            }
        }
        if !cols.is_empty() {
            for &v in &region {
                if !fixed[v as usize] {
                    push_out(&mut x[v as usize], cols, clear);
                }
            }
        }
        c = scan(x, KEEP);
        if c.count == 0 || !c.complete {
            break;
        }
        if c.count < best {
            best = c.count;
            best_x.copy_from_slice(x);
        } else {
            grow = (grow + 1).min(o.max_grow);
        }
    }
    // Never worse than the best round (nor than the start).
    if !c.complete || c.count > best {
        x.copy_from_slice(&best_x);
        c.count = best;
        c.complete = true;
    }
    rep.after = c.count;
    rep.complete = c.complete;
    let mut moved = vec![false; n];
    for i in 0..n {
        if x[i] != start[i] {
            moved[i] = true;
            rep.moved += 1;
            rep.max_move = rep.max_move.max(length(sub(x[i], start[i])));
        }
    }
    (rep, moved)
}

/// The separate step (module notes, 3): every edge of a crossing pair that
/// passes through the other triangle, its nearer end taken back across the
/// triangle's plane; the moves averaged per vertex.
fn separate(
    x: &mut [Point3],
    tris: &[[u32; 3]],
    fixed: &[bool],
    pairs: &[[u32; 2]],
    clear: f32,
    acc: &mut [([f32; 3], u32)],
) {
    let mut touched: Vec<u32> = Vec::new();
    let mut add_move = |acc: &mut [([f32; 3], u32)], v: u32, d: [f32; 3]| {
        let a = &mut acc[v as usize];
        if a.1 == 0 {
            touched.push(v);
        }
        a.0 = add(a.0, d);
        a.1 += 1;
    };
    for &[ti, si] in pairs {
        for (ta, sb) in [(ti, si), (si, ti)] {
            let (t, s) = (tris[ta as usize], tris[sb as usize]);
            let tp: [P; 3] = t.map(|v| p64(x[v as usize]));
            let q = t.map(|v| x[v as usize]);
            let nrm = cross(sub(q[1], q[0]), sub(q[2], q[0]));
            let nl = length(nrm);
            if !(nl > 0.0) {
                continue;
            }
            let nrm = scale(nrm, 1.0 / nl);
            for k in 0..3 {
                let (a, b) = (s[k], s[(k + 1) % 3]);
                if t.contains(&a) || t.contains(&b) {
                    continue;
                }
                if !segment_pierces(tp, p64(x[a as usize]), p64(x[b as usize])) {
                    continue;
                }
                let (da, db) = (dot(sub(x[a as usize], q[0]), nrm), dot(sub(x[b as usize], q[0]), nrm));
                // The end nearer the plane goes back across it; the
                // other if that one is pinned.
                let (v, d) = if (da.abs() <= db.abs() && !fixed[a as usize]) || fixed[b as usize] {
                    (a, da)
                } else {
                    (b, db)
                };
                // Total move: across the plane to half a clearance past it.
                let total = d.abs() + 0.5 * clear;
                let sgn = if d >= 0.0 { -1.0 } else { 1.0 };
                let tri_free = t.iter().any(|&u| !fixed[u as usize]);
                let mine = if fixed[v as usize] {
                    0.0
                } else if tri_free {
                    0.5
                } else {
                    1.0
                };
                if mine > 0.0 {
                    add_move(acc, v, scale(nrm, sgn * total * mine));
                }
                if tri_free && mine < 1.0 {
                    for &u in &t {
                        if !fixed[u as usize] {
                            add_move(acc, u, scale(nrm, -sgn * total * (1.0 - mine)));
                        }
                    }
                }
            }
        }
    }
    touched.sort_unstable();
    for &v in &touched {
        let a = &mut acc[v as usize];
        x[v as usize] = add(x[v as usize], scale(a.0, 1.0 / a.1 as f32));
        *a = ([0.0; 3], 0);
    }
}

/// Pushes `q` out of every collider to `clear` outside (pushed out of one,
/// a point can land in another, so all are asked again until none pushes;
/// at most 4 rounds).
fn push_out<C: Borrow<ClothCollider>>(q: &mut Point3, cols: &[C], clear: f32) {
    for _ in 0..4 {
        let mut pushed = false;
        for col in cols {
            if let Some(hit) = col.borrow().query(*q, clear + 0.05) {
                if hit.signed_distance < clear {
                    *q = add(hit.point, scale(hit.normal, clear));
                    pushed = true;
                }
            }
        }
        if !pushed {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::cloth::ClothOptions;

    /// A 30 x 10 strip of 2 cm quads folded in half, the upper half off
    /// the lower's grid lines and 4 cm above it, a 3 x 3 patch of the upper
    /// half pushed 1.5 cm through the lower.
    fn crossed_strip() -> (Vec<Point3>, Vec<[u32; 3]>) {
        strip(-0.015)
    }

    /// The strip with the patch at height `dent` (0.04: not pushed).
    fn strip(dent_y: f32) -> (Vec<Point3>, Vec<[u32; 3]>) {
        let (nu, nv, e) = (30u32, 10u32, 0.02f32);
        let w = nu + 1;
        let mut x = Vec::new();
        for v in 0..=nv {
            for u in 0..=nu {
                let dent = (22..=24).contains(&u) && (4..=6).contains(&v);
                x.push(if u <= 15 {
                    [u as f32 * e, 0.0, v as f32 * e]
                } else {
                    [(30 - u) as f32 * e + 0.0033, if dent { dent_y } else { 0.04 }, v as f32 * e + 0.0071]
                });
            }
        }
        let mut tris = Vec::new();
        for v in 0..nv {
            for u in 0..nu {
                let a = v * w + u;
                tris.push([a, a + 1, a + w + 1]);
                tris.push([a, a + w + 1, a + w]);
            }
        }
        (x, tris)
    }

    fn none() -> &'static [&'static ClothCollider] {
        &[]
    }

    #[test]
    fn untangle_resolves_a_crossed_sheet() {
        let (mut x, tris) = crossed_strip();
        let x0 = x.clone();
        // Pin the lower half's first column: pins never move.
        let pins: Vec<u32> = (0..=10).map(|v| v * 31).collect();
        let (flat, _) = strip(0.04);
        let rep = untangle(&mut x, &tris, &pins, Some(&flat), none(), &UntangleOptions::default()).unwrap();
        assert!(rep.before > 0 && rep.before_complete, "{rep:?}");
        assert_eq!((rep.after, rep.complete), (0, true), "{rep:?}");
        assert_eq!(crossings_triangles_capped(&x, &tris, u64::MAX, 0).count, 0);
        for &p in &pins {
            assert_eq!(x[p as usize], x0[p as usize]);
        }
        // Only the crossing region moved: the strip's far end did not.
        assert_eq!(x[15], x0[15]);
        assert!(rep.moved > 0 && rep.moved < x.len() / 2, "{rep:?}");
        // The same bits again.
        let (mut y, _) = crossed_strip();
        let again = untangle(&mut y, &tris, &pins, Some(&flat), none(), &UntangleOptions::default()).unwrap();
        assert_eq!(again, rep);
        assert!(x.iter().zip(&y).all(|(a, b)| a.map(f32::to_bits) == b.map(f32::to_bits)));
    }

    #[test]
    fn a_cloth_free_of_crossings_is_left_as_it_is() {
        let m = Mesh::grid(10, 10, 1.0, 1.0);
        let tris = m.to_triangles();
        let mut x = m.positions().to_vec();
        let rep = untangle(&mut x, &tris, &[], None, none(), &UntangleOptions::default()).unwrap();
        assert_eq!((rep.before, rep.after, rep.rounds, rep.moved), (0, 0, 0, 0));
        assert_eq!(x, m.positions());
    }

    #[test]
    fn the_simulation_untangles_and_refuses_another_mesh() {
        let (x, tris) = crossed_strip();
        let idx: Vec<u32> = tris.iter().flatten().copied().collect();
        let mesh = Mesh::from_triangles(&x, &idx).unwrap();
        let opts = ClothOptions { self_collision: true, ..ClothOptions::default() };
        let (flat, _) = strip(0.04);
        let rest = crate::ops::cloth::ClothRest::from_positions(flat);
        let mut sim = ClothSim::with_rest(&mesh, &rest, &[], &opts).unwrap();
        let rep = sim.untangle(&mesh, none(), &UntangleOptions::default()).unwrap();
        assert!(rep.before > 0 && rep.after == 0 && rep.complete, "{rep:?}");
        assert_eq!(crossings_triangles_capped(sim.positions(), &tris, u64::MAX, 0).count, 0);
        let other = Mesh::grid(3, 3, 1.0, 1.0);
        assert!(matches!(sim.untangle(&other, none(), &UntangleOptions::default()), Err(ClothError::BadOption("mesh", _))));
        let bad = UntangleOptions { smooth: 65, ..UntangleOptions::default() };
        assert!(matches!(sim.untangle(&mesh, none(), &bad), Err(ClothError::BadOption("smooth", _))));
    }
}
