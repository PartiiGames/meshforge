//! Local adaptive refinement of an indexed triangle mesh that keeps the
//! original vertex order.
//!
//! [`refine_region`] splits the triangles of a region 1:4 ("red" refinement)
//! once per level and closes the region with red-green conformity (Bank,
//! Sherman & Weiser 1983): a neighbour with one split edge is bisected
//! ("green"), a neighbour with two or more becomes red, so the result has no
//! T-junctions. Old vertices keep their index, position and every attribute;
//! new vertices are **appended** after them.
//!
//! New vertex positions come from the interpolating modified butterfly scheme
//! (Dyn, Levin & Gregory 1990, 8-point regular stencil; Zorin, Schröder &
//! Sweldens 1996 for extraordinary vertices), so old vertices stay where they
//! are and the new ones land on a smooth surface through them, not on the flat
//! triangles. Edges near open boundaries or non-manifold fans fall back to the
//! midpoint.
//!
//! Every new vertex records two stencils over the *original* vertices
//! ([`ParentMap`]): the butterfly (`smooth`, may have negative weights; for
//! positions, normals and morph deltas) and the edge midpoint (`linear`,
//! convex; for UVs, colours and skin weights). Both are linear, so
//! `refine(rest + delta) = refine(rest) + smooth(delta)`: a morph retargeted
//! with the smooth stencil deforms the refined mesh exactly as refining the
//! deformed coarse mesh would (see [`retarget_morphs`]).
//!
//! Input vertices may be split at attribute seams (glTF style): the
//! refinement works on vertices welded by exact position, and an edge on a
//! seam gets one new vertex per side with the same position and morph
//! deltas, so seams never crack.
//!
//! Single-threaded, no hashing order leaks into the output: the same input
//! gives the same bytes on every platform and thread count.

use crate::hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::fmt;

/// A sparse row of weights over the original vertices, sorted by index.
pub type Row = Vec<(u32, f64)>;

/// Compressed rows: one sparse weight row per new vertex.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stencil {
    offsets: Vec<u32>,
    idx: Vec<u32>,
    w: Vec<f64>,
}

impl Stencil {
    fn push(&mut self, row: &[(u32, f64)]) {
        if self.offsets.is_empty() {
            self.offsets.push(0);
        }
        for &(i, w) in row {
            self.idx.push(i);
            self.w.push(w);
        }
        self.offsets.push(self.idx.len() as u32);
    }

    /// Number of rows.
    pub fn len(&self) -> usize {
        self.offsets.len().saturating_sub(1)
    }

    /// True if there are no rows.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Row `i`: original vertex indices and weights (sorted by index).
    pub fn row(&self, i: usize) -> (&[u32], &[f64]) {
        let a = self.offsets[i] as usize;
        let b = self.offsets[i + 1] as usize;
        (&self.idx[a..b], &self.w[a..b])
    }

    /// Total stored weights (all rows).
    pub fn nnz(&self) -> usize {
        self.idx.len()
    }
}

/// How each appended vertex relates to the original vertices.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParentMap {
    /// Number of original vertices (they keep indices `0..num_old`).
    pub num_old: usize,
    /// Immediate parents of each new vertex (vertex `num_old + i`): the two
    /// ends of the edge it splits, in final numbering (a parent may itself be
    /// a new vertex from an earlier level).
    pub parents: Vec<[u32; 2]>,
    /// Refinement level that created each new vertex (1-based).
    pub level: Vec<u8>,
    /// Butterfly weights over original vertices (positions, normals, morph deltas).
    pub smooth: Stencil,
    /// Midpoint weights over original vertices (UVs, colours, skin weights; convex).
    pub linear: Stencil,
}

impl ParentMap {
    /// Number of appended vertices.
    pub fn num_new(&self) -> usize {
        self.parents.len()
    }

    /// Total vertex count after refinement.
    pub fn num_total(&self) -> usize {
        self.num_old + self.num_new()
    }

    fn apply<const N: usize>(st: &Stencil, old: &[[f32; N]]) -> Vec<[f32; N]> {
        (0..st.len())
            .map(|i| {
                let (ix, w) = st.row(i);
                let mut acc = [0f64; N];
                for (&j, &w) in ix.iter().zip(w) {
                    let v = &old[j as usize];
                    for k in 0..N {
                        acc[k] += w * v[k] as f64;
                    }
                }
                acc.map(|x| x as f32)
            })
            .collect()
    }

    /// Values of a per-vertex attribute for the new vertices, by the
    /// butterfly stencil (`old.len()` must be `num_old`).
    pub fn apply_smooth<const N: usize>(&self, old: &[[f32; N]]) -> Vec<[f32; N]> {
        Self::apply(&self.smooth, old)
    }

    /// Values of a per-vertex attribute for the new vertices, by the edge
    /// midpoint stencil (convex: stays inside the range of the parents).
    pub fn apply_linear<const N: usize>(&self, old: &[[f32; N]]) -> Vec<[f32; N]> {
        Self::apply(&self.linear, old)
    }

    /// `old` followed by the smooth values of the new vertices.
    pub fn extend_smooth<const N: usize>(&self, old: &[[f32; N]]) -> Vec<[f32; N]> {
        let mut v = old.to_vec();
        v.extend(self.apply_smooth(old));
        v
    }

    /// `old` followed by the linear values of the new vertices.
    pub fn extend_linear<const N: usize>(&self, old: &[[f32; N]]) -> Vec<[f32; N]> {
        let mut v = old.to_vec();
        v.extend(self.apply_linear(old));
        v
    }

    /// Unit normals for the new vertices: the smooth stencil of the old
    /// normals, renormalised (falls back to the linear stencil if the smooth
    /// sum cancels out).
    pub fn apply_normals(&self, old: &[[f32; 3]]) -> Vec<[f32; 3]> {
        let s = self.apply_smooth(old);
        let l = self.apply_linear(old);
        s.into_iter()
            .zip(l)
            .map(|(a, b)| {
                let n = norm3(a);
                if n > 1e-6 {
                    a.map(|x| x / n)
                } else {
                    let m = norm3(b).max(1e-12);
                    b.map(|x| x / m)
                }
            })
            .collect()
    }

    /// Skin weights for the new vertices: the linear stencil of the parents'
    /// influences (so a new vertex is bound to the same bones as its
    /// neighbours, Jaw and tongue included), the `K` largest kept (ties by
    /// bone index), renormalised to sum to 1.
    pub fn apply_skin<const K: usize>(
        &self,
        joints: &[[u16; K]],
        weights: &[[f32; K]],
    ) -> (Vec<[u16; K]>, Vec<[f32; K]>) {
        let mut oj = Vec::with_capacity(self.num_new());
        let mut ow = Vec::with_capacity(self.num_new());
        let mut acc: BTreeMap<u16, f64> = BTreeMap::new();
        for i in 0..self.linear.len() {
            acc.clear();
            let (ix, w) = self.linear.row(i);
            for (&j, &a) in ix.iter().zip(w) {
                for k in 0..K {
                    let wt = weights[j as usize][k];
                    if wt > 0.0 {
                        *acc.entry(joints[j as usize][k]).or_insert(0.0) += a * wt as f64;
                    }
                }
            }
            let mut v: Vec<(u16, f64)> = acc.iter().map(|(&b, &w)| (b, w)).collect();
            v.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            v.truncate(K);
            let sum: f64 = v.iter().map(|x| x.1).sum();
            let mut jj = [0u16; K];
            let mut ww = [0f32; K];
            for (k, &(b, w)) in v.iter().enumerate() {
                jj[k] = b;
                ww[k] = if sum > 0.0 { (w / sum) as f32 } else { 0.0 };
            }
            oj.push(jj);
            ow.push(ww);
        }
        (oj, ow)
    }
}

/// Settings for [`refine_region`].
#[derive(Clone, Debug)]
pub struct RefineOptions {
    /// Place new vertices with the butterfly scheme (default) or at edge midpoints.
    pub smooth: bool,
    /// Weld input vertices by exact position before building topology
    /// (default true; needed for glTF data split at UV seams).
    pub weld: bool,
    /// Flip edges inside the refined patch (and its first ring) where that
    /// raises the smaller minimum angle of the two triangles, between nearly
    /// coplanar triangles only (default true). Cleans up closure slivers;
    /// vertices and attributes are untouched.
    pub flip: bool,
    /// Triangles whose smallest angle is below this (degrees) are not seeded
    /// for 1:4 splitting (that would make four slivers); the closure may
    /// still bisect them through their longest edge. Default 15.
    pub min_red_angle_deg: f32,
}

impl Default for RefineOptions {
    fn default() -> Self {
        RefineOptions {
            smooth: true,
            weld: true,
            flip: true,
            min_red_angle_deg: 15.0,
        }
    }
}

/// Input errors of [`refine_region`].
#[derive(Clone, Debug, PartialEq)]
pub enum RefineError {
    /// A triangle references a vertex that does not exist.
    IndexOutOfRange {
        /// Triangle.
        triangle: usize,
    },
    /// `levels` must have one entry per vertex.
    LevelsLength {
        /// Entries given.
        got: usize,
        /// Vertices.
        expected: usize,
    },
    /// More than [`MAX_LEVELS`] levels requested.
    TooManyLevels(u8),
}

impl fmt::Display for RefineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RefineError::IndexOutOfRange { triangle } => {
                write!(f, "triangle {triangle} references a missing vertex")
            }
            RefineError::LevelsLength { got, expected } => {
                write!(f, "levels has {got} entries, the mesh {expected} vertices")
            }
            RefineError::TooManyLevels(l) => write!(f, "{l} levels (max {MAX_LEVELS})"),
        }
    }
}
impl std::error::Error for RefineError {}

/// Deepest refinement supported (each level multiplies local triangle count by 4).
pub const MAX_LEVELS: u8 = 4;

/// Result of [`refine_region`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Refined {
    /// Triangles over the extended vertex list. Slot `t < old_triangles` holds
    /// the first child of original triangle `t` (the triangle itself if it was
    /// not touched); the other children follow, appended.
    pub triangles: Vec<[u32; 3]>,
    /// Original triangle each output triangle came from.
    pub source: Vec<u32>,
    /// Positions of every vertex (originals unchanged, then the new ones).
    pub positions: Vec<[f32; 3]>,
    /// Stencils of the appended vertices.
    pub parent_map: ParentMap,
    /// Number of input triangles.
    pub old_triangles: usize,
}

impl Refined {
    /// Triangles added by the refinement.
    pub fn added_triangles(&self) -> usize {
        self.triangles.len() - self.old_triangles
    }
}

#[derive(Clone, Copy)]
struct Tri {
    g: [u32; 3],
    src: u32,
    slot: bool,
}

fn norm3(a: [f32; 3]) -> f32 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

fn ekey(a: u32, b: u32) -> (u32, u32) {
    if a < b {
        (a, b)
    } else {
        (b, a)
    }
}

/// Refines the triangles whose three vertices have `levels >= k`, for
/// `k = 1..=max(levels)`, keeping vertex order (see the module docs).
///
/// `levels` has one entry per vertex: 0 leaves the vertex's triangles alone,
/// `n` asks for `n` levels around it. Levels are graded first so neighbours
/// differ by at most one (a level-2 patch always sits inside level-1 red
/// triangles, which keeps the closure from bisecting a triangle twice).
pub fn refine_region(
    positions: &[[f32; 3]],
    triangles: &[[u32; 3]],
    levels: &[u8],
    opts: &RefineOptions,
) -> Result<Refined, RefineError> {
    refine_region_protected(positions, triangles, levels, &[], opts)
}

/// [`refine_region`] that never splits the original triangles marked in
/// `protect` (one flag per triangle; empty = none): their edges are not
/// split, so red triangles next to them stay whole, the closure stops at
/// them, and a neighbour with two split edges whose longest edge is
/// protected is cut as a corner triangle plus a quad (the better diagonal).
/// This is how a caller rejects one spot without the closure reaching it
/// from further away.
pub fn refine_region_protected(
    positions: &[[f32; 3]],
    triangles: &[[u32; 3]],
    levels: &[u8],
    protect: &[bool],
    opts: &RefineOptions,
) -> Result<Refined, RefineError> {
    let n = positions.len();
    if levels.len() != n {
        return Err(RefineError::LevelsLength {
            got: levels.len(),
            expected: n,
        });
    }
    for (t, tri) in triangles.iter().enumerate() {
        if tri.iter().any(|&i| i as usize >= n) {
            return Err(RefineError::IndexOutOfRange { triangle: t });
        }
    }
    let max_level = levels.iter().copied().max().unwrap_or(0);
    if max_level > MAX_LEVELS {
        return Err(RefineError::TooManyLevels(max_level));
    }

    // ---- weld by exact position (deterministic ids: first occurrence) ----
    let (mut gw, mut wrep) = if opts.weld {
        weld(positions)
    } else {
        ((0..n as u32).collect(), (0..n as u32).collect())
    };
    let nw0 = wrep.len();
    let mut wpos: Vec<[f64; 3]> = wrep
        .iter()
        .map(|&g| positions[g as usize].map(|x| x as f64))
        .collect();
    // Smooth rows of welded vertices (over original g reps); None = original.
    let mut wsmooth: Vec<Option<Row>> = vec![None; nw0];

    // ---- graded target levels on welded vertices ----
    let mut wt = vec![0u8; nw0];
    for (g, &l) in levels.iter().enumerate() {
        let w = gw[g] as usize;
        wt[w] = wt[w].max(l);
    }
    {
        let mut edges: Vec<(u32, u32)> = Vec::with_capacity(triangles.len() * 3);
        for t in triangles {
            for k in 0..3 {
                let (a, b) = (gw[t[k] as usize], gw[t[(k + 1) % 3] as usize]);
                if a != b {
                    edges.push(ekey(a, b));
                }
            }
        }
        edges.sort_unstable();
        edges.dedup();
        for _ in 0..max_level {
            let mut changed = false;
            for &(a, b) in &edges {
                let (ta, tb) = (wt[a as usize], wt[b as usize]);
                if ta > tb + 1 {
                    wt[b as usize] = ta - 1;
                    changed = true;
                } else if tb > ta + 1 {
                    wt[a as usize] = tb - 1;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }

    let mut tris: Vec<Tri> = triangles
        .iter()
        .enumerate()
        .map(|(i, t)| Tri {
            g: *t,
            src: i as u32,
            slot: true,
        })
        .collect();
    let mut pm = ParentMap {
        num_old: n,
        ..ParentMap::default()
    };
    let mut glin: Vec<Row> = Vec::new(); // linear rows of new g vertices (index g - n)

    for k in 1..=max_level {
        let w_of = |g: u32, gw: &Vec<u32>| gw[g as usize];
        // Welded triangle list for this level.
        let wtris: Vec<[u32; 3]> = tris.iter().map(|t| t.g.map(|g| w_of(g, &gw))).collect();
        let topo = Topo::new(wpos.len(), &wtris);
        // Edges that must not be split: those of protected original
        // triangles (never split, so still whole at every level).
        let mut forbidden: FxHashSet<(u32, u32)> = FxHashSet::default();
        for (t, w) in tris.iter().zip(&wtris) {
            if protect.get(t.src as usize).copied().unwrap_or(false) {
                for j in 0..3 {
                    forbidden.insert(ekey(w[j], w[(j + 1) % 3]));
                }
            }
        }
        let has_forbidden =
            |t: &[u32; 3]| (0..3).any(|j| forbidden.contains(&ekey(t[j], t[(j + 1) % 3])));

        // Red set and closure.
        let mut red: Vec<bool> = wtris
            .iter()
            .map(|t| {
                t.iter().all(|&w| wt[w as usize] >= k)
                    && !degenerate(t)
                    && !has_forbidden(t)
                    && min_angle_w(t, &wpos) >= (opts.min_red_angle_deg as f64).to_radians()
            })
            .collect();
        let mut split: FxHashMap<(u32, u32), u32> = FxHashMap::default(); // welded edge -> new welded id (later)
        let mut split_order: Vec<(u32, u32)> = Vec::new();
        let mark = |a: u32, b: u32,
                        split: &mut FxHashMap<(u32, u32), u32>,
                        order: &mut Vec<(u32, u32)>| {
            let key = ekey(a, b);
            if let std::collections::hash_map::Entry::Vacant(e) = split.entry(key) {
                e.insert(u32::MAX);
                order.push(key);
            }
        };
        for (i, t) in wtris.iter().enumerate() {
            if red[i] {
                for j in 0..3 {
                    mark(t[j], t[(j + 1) % 3], &mut split, &mut split_order);
                }
            }
        }
        // Halo: the region's vertices and their first ring.
        let mut halo: Vec<bool> = (0..wpos.len()).map(|w| wt[w] >= k).collect();
        for t in &wtris {
            if t.iter().any(|&w| wt[w as usize] >= k) {
                for &w in t {
                    halo[w as usize] = true;
                }
            }
        }
        // Longest-edge closure (Rivara 1984): a triangle with any split edge
        // also gets its longest edge split, so a neighbour is only ever
        // bisected through its longest edge and angles stay bounded.
        loop {
            let mut changed = false;
            for (i, t) in wtris.iter().enumerate() {
                if red[i] || degenerate(t) {
                    continue;
                }
                let c = (0..3)
                    .filter(|&j| split.contains_key(&ekey(t[j], t[(j + 1) % 3])))
                    .count();
                if c == 3 {
                    red[i] = true;
                    continue;
                }
                if c == 0 {
                    continue;
                }
                if !t.iter().any(|&w| halo[w as usize]) {
                    // Outside the halo: no longest-edge propagation (it would
                    // run long fans across a coarse mesh); plain red-green.
                    if c == 2 && !has_forbidden(t) {
                        red[i] = true;
                        changed = true;
                        for j in 0..3 {
                            mark(t[j], t[(j + 1) % 3], &mut split, &mut split_order);
                        }
                    }
                    continue;
                }
                let j = longest(t, &wpos);
                let lk = ekey(t[j], t[(j + 1) % 3]);
                if !split.contains_key(&lk) && !forbidden.contains(&lk) {
                    mark(t[j], t[(j + 1) % 3], &mut split, &mut split_order);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        if split_order.is_empty() {
            continue;
        }

        // New welded vertices, in deterministic order.
        let mut new_wpos = Vec::with_capacity(split_order.len());
        for &(a, b) in &split_order {
            let st = if opts.smooth {
                topo.butterfly(a, b, &wpos)
            } else {
                vec![(a, 0.5), (b, 0.5)]
            };
            let mut p = [0f64; 3];
            let mut row: BTreeMap<u32, f64> = BTreeMap::new();
            for &(u, c) in &st {
                let q = wpos[u as usize];
                for d in 0..3 {
                    p[d] += c * q[d];
                }
                match &wsmooth[u as usize] {
                    None => *row.entry(wrep[u as usize]).or_insert(0.0) += c,
                    Some(r) => {
                        for &(o, x) in r {
                            *row.entry(o).or_insert(0.0) += c * x;
                        }
                    }
                }
            }
            let id = wpos.len() as u32 + new_wpos.len() as u32;
            *split.get_mut(&(a, b)).expect("marked") = id;
            new_wpos.push((p, row.into_iter().filter(|x| x.1 != 0.0).collect::<Row>()));
            wt.push(wt[a as usize].min(wt[b as usize]));
        }
        let first_new_w = wpos.len();
        for (p, row) in new_wpos {
            wpos.push(p);
            wsmooth.push(Some(row));
            wrep.push(u32::MAX); // set when the first g variant is created
        }

        // g variants per (g, g) edge, created in triangle order.
        let mut gsplit: FxHashMap<(u32, u32), u32> = FxHashMap::default();
        let mut new_tris: Vec<Tri> = Vec::with_capacity(tris.len() + 3 * split_order.len());
        let mut extra: Vec<Tri> = Vec::new();
        for (i, t) in tris.iter().enumerate() {
            let w = wtris[i];
            let mids: [Option<u32>; 3] = std::array::from_fn(|j| {
                let (wa, wb) = (w[j], w[(j + 1) % 3]);
                if wa == wb {
                    return None;
                }
                let nwid = *split.get(&ekey(wa, wb))?;
                let (ga, gb) = (t.g[j], t.g[(j + 1) % 3]);
                let key = ekey(ga, gb);
                Some(*gsplit.entry(key).or_insert_with(|| {
                    let g = (n + pm.parents.len()) as u32;
                    let lin = |x: u32, glin: &Vec<Row>| -> Row {
                        if (x as usize) < n {
                            vec![(x, 1.0)]
                        } else {
                            glin[x as usize - n].clone()
                        }
                    };
                    let mut row: BTreeMap<u32, f64> = BTreeMap::new();
                    for &(o, c) in lin(key.0, &glin).iter().chain(lin(key.1, &glin).iter()) {
                        *row.entry(o).or_insert(0.0) += 0.5 * c;
                    }
                    glin.push(row.into_iter().collect());
                    pm.parents.push([key.0, key.1]);
                    pm.level.push(k);
                    gw.push(nwid);
                    if wrep[nwid as usize] == u32::MAX {
                        wrep[nwid as usize] = g;
                    }
                    g
                }))
            });
            let [a, b, c] = t.g;
            let child = |g: [u32; 3], first: bool| Tri {
                g,
                src: t.src,
                slot: t.slot && first,
            };
            let ns = mids.iter().filter(|m| m.is_some()).count();
            match ns {
                0 => new_tris.push(*t),
                3 => {
                    let (mab, mbc, mca) = (mids[0].unwrap(), mids[1].unwrap(), mids[2].unwrap());
                    new_tris.push(child([a, mab, mca], true));
                    extra.push(child([mab, b, mbc], false));
                    extra.push(child([mca, mbc, c], false));
                    extra.push(child([mab, mbc, mca], false));
                }
                1 => {
                    let j = mids.iter().position(|m| m.is_some()).unwrap();
                    let m = mids[j].unwrap();
                    let (p, q, r) = (t.g[j], t.g[(j + 1) % 3], t.g[(j + 2) % 3]);
                    new_tris.push(child([p, m, r], true));
                    extra.push(child([m, q, r], false));
                }
                _ if mids[longest(&w, &wpos)].is_none() => {
                    // The longest edge is protected: a corner triangle at the
                    // vertex the two split edges share, and the remaining
                    // quad cut along its better diagonal.
                    let j = longest(&w, &wpos);
                    let (a, b, c) = (t.g[j], t.g[(j + 1) % 3], t.g[(j + 2) % 3]);
                    let (m1, m2) = (mids[(j + 1) % 3].expect("two split"), mids[(j + 2) % 3].expect("two split"));
                    let wp = |g: u32| wpos[gw[g as usize] as usize];
                    let q = |x: [u32; 3]| {
                        let p: [[f64; 3]; 3] = x.map(wp);
                        min_angle_w(&[0, 1, 2], &p)
                    };
                    let d1 = q([a, b, m1]).min(q([a, m1, m2]));
                    let d2 = q([a, b, m2]).min(q([b, m1, m2]));
                    new_tris.push(child([m1, c, m2], true));
                    if d1 >= d2 {
                        extra.push(child([a, b, m1], false));
                        extra.push(child([a, m1, m2], false));
                    } else {
                        extra.push(child([a, b, m2], false));
                        extra.push(child([b, m1, m2], false));
                    }
                }
                _ => {
                    // Longest edge (a, b) plus one more.
                    let j = longest(&w, &wpos);
                    let (a, b, c) = (t.g[j], t.g[(j + 1) % 3], t.g[(j + 2) % 3]);
                    let m = mids[j].expect("closure splits the longest edge");
                    if let Some(nn) = mids[(j + 1) % 3] {
                        new_tris.push(child([a, m, c], true));
                        extra.push(child([m, b, nn], false));
                        extra.push(child([m, nn, c], false));
                    } else {
                        let nn = mids[(j + 2) % 3].expect("two split edges");
                        new_tris.push(child([m, b, c], true));
                        extra.push(child([a, m, nn], false));
                        extra.push(child([nn, m, c], false));
                    }
                }
            }
        }
        // Keep slot holders in place, children of this level after them.
        new_tris.extend(extra);
        tris = new_tris;
        debug_assert!(wrep[first_new_w..].iter().all(|&g| g != u32::MAX));
    }

    // ---- assemble ----
    for (i, row) in glin.iter().enumerate() {
        pm.linear.push(row);
        let w = gw[n + i] as usize;
        pm.smooth
            .push(wsmooth[w].as_deref().expect("new vertex has a smooth row"));
    }
    let mut positions_out = positions.to_vec();
    for i in 0..pm.num_new() {
        let w = gw[n + i] as usize;
        positions_out.push(wpos[w].map(|x| x as f32));
    }
    let nt = triangles.len();
    let mut out = vec![[0u32; 3]; nt];
    let mut source: Vec<u32> = (0..nt as u32).collect();
    for t in &tris {
        if t.slot {
            out[t.src as usize] = t.g;
        }
    }
    for t in &tris {
        if !t.slot {
            out.push(t.g);
            source.push(t.src);
        }
    }
    if pm.smooth.offsets.is_empty() {
        pm.smooth.offsets.push(0);
        pm.linear.offsets.push(0);
    }
    if opts.flip && pm.num_new() > 0 {
        let touched: Vec<bool> = (0..out.len())
            .map(|i| i >= nt || out[i] != triangles[i])
            .collect();
        flip_pass(&positions_out, &mut out, &touched, n as u32);
    }
    Ok(Refined {
        triangles: out,
        source,
        positions: positions_out,
        parent_map: pm,
        old_triangles: nt,
    })
}

fn angles(p: &[[f32; 3]], t: [u32; 3]) -> f64 {
    let q = t.map(|i| p[i as usize].map(|x| x as f64));
    let mut m = f64::INFINITY;
    for k in 0..3 {
        let (o, a, b) = (q[k], q[(k + 1) % 3], q[(k + 2) % 3]);
        let u = [a[0] - o[0], a[1] - o[1], a[2] - o[2]];
        let v = [b[0] - o[0], b[1] - o[1], b[2] - o[2]];
        let nu = (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt();
        let nv = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        if nu == 0.0 || nv == 0.0 {
            return 0.0;
        }
        let c = ((u[0] * v[0] + u[1] * v[1] + u[2] * v[2]) / (nu * nv)).clamp(-1.0, 1.0);
        m = m.min(c.acos());
    }
    m
}

fn tnormal(p: &[[f32; 3]], t: [u32; 3]) -> [f64; 3] {
    let q = t.map(|i| p[i as usize].map(|x| x as f64));
    let u = [q[1][0] - q[0][0], q[1][1] - q[0][1], q[1][2] - q[0][2]];
    let v = [q[2][0] - q[0][0], q[2][1] - q[0][1], q[2][2] - q[0][2]];
    let n = [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ];
    let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    if l == 0.0 {
        [0.0; 3]
    } else {
        n.map(|x| x / l)
    }
}

fn ndot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Min-angle-improving flips between a touched triangle and any neighbour
/// (deterministic: triangle order, edge order, a few passes).
fn flip_pass(p: &[[f32; 3]], tris: &mut [[u32; 3]], touched: &[bool], num_old: u32) {
    let cos_planar = 30f64.to_radians().cos();
    let mut he: FxHashMap<(u32, u32), u32> = FxHashMap::default();
    for (i, t) in tris.iter().enumerate() {
        for j in 0..3 {
            he.insert((t[j], t[(j + 1) % 3]), i as u32);
        }
    }
    let mut active: Vec<bool> = touched.to_vec();
    for _ in 0..6 {
        let mut any = false;
        for i in 0..tris.len() {
            if !active[i] {
                continue;
            }
            for j in 0..3 {
                let t = tris[i];
                let (a, b, c) = (t[j], t[(j + 1) % 3], t[(j + 2) % 3]);
                let Some(&o) = he.get(&(b, a)) else { continue };
                let o = o as usize;
                if o == i {
                    continue;
                }
                let u = tris[o];
                let k = (0..3).find(|&k| u[k] == b && u[(k + 1) % 3] == a);
                let Some(k) = k else { continue };
                let d = u[(k + 2) % 3];
                if c == d || he.contains_key(&(c, d)) || he.contains_key(&(d, c)) {
                    continue;
                }
                // Only between triangles that both use a new vertex: triangles
                // of original vertices keep their original connectivity.
                if !t.iter().any(|&v| v >= num_old) || !u.iter().any(|&v| v >= num_old) {
                    continue;
                }
                let (n1, n2) = (tnormal(p, t), tnormal(p, u));
                if ndot(n1, n2) < cos_planar {
                    continue;
                }
                let (t1, t2) = ([a, d, c], [d, b, c]);
                let (m1, m2) = (tnormal(p, t1), tnormal(p, t2));
                let navg = [n1[0] + n2[0], n1[1] + n2[1], n1[2] + n2[2]];
                if ndot(m1, navg) <= 0.0 || ndot(m2, navg) <= 0.0 || ndot(m1, m2) < cos_planar {
                    continue;
                }
                let before = angles(p, t).min(angles(p, u));
                let after = angles(p, t1).min(angles(p, t2));
                if after <= before + 1e-4 {
                    continue;
                }
                for x in [t, u] {
                    for q in 0..3 {
                        he.remove(&(x[q], x[(q + 1) % 3]));
                    }
                }
                tris[i] = t1;
                tris[o] = t2;
                for (idx, x) in [(i, t1), (o, t2)] {
                    for q in 0..3 {
                        he.insert((x[q], x[(q + 1) % 3]), idx as u32);
                    }
                }
                active[o] = true;
                any = true;
                break;
            }
        }
        if !any {
            break;
        }
    }
}

/// Angle tolerance for "no sharper" (0.05 degrees, in radians): smooth
/// placement moves a bisected sliver's children by thousandths of a degree.
const ANGLE_TOL: f64 = 0.05 * std::f64::consts::PI / 180.0;

/// Original triangles the refinement made worse at rest: a child's smallest
/// angle falls below min(parent's smallest angle, 10 degrees) by more than
/// 0.05 degrees. Empty means no triangle is sharper than the one it came
/// from (a sliver's children may stay as sharp as the sliver, never
/// sharper), so the patch's minimum angle is no worse. Sorted.
pub fn rest_quality_bad(positions: &[[f32; 3]], triangles: &[[u32; 3]], r: &Refined) -> Vec<u32> {
    let nt = triangles.len();
    let lim = 10f64.to_radians();
    let mut child_min = vec![f64::INFINITY; nt];
    let mut touched = vec![false; nt];
    for (i, t) in r.triangles.iter().enumerate() {
        let s = r.source[i] as usize;
        if i >= nt || *t != triangles[s] {
            touched[s] = true;
        }
        let a = angles(&r.positions, *t);
        child_min[s] = child_min[s].min(a);
    }
    (0..nt)
        .filter(|&s| {
            touched[s] && {
                let pa = angles(positions, triangles[s]);
                child_min[s] < pa.min(lim) - ANGLE_TOL
            }
        })
        .map(|s| s as u32)
        .collect()
}

/// True if [`rest_quality_bad`] finds nothing.
pub fn rest_quality_ok(positions: &[[f32; 3]], triangles: &[[u32; 3]], r: &Refined) -> bool {
    rest_quality_bad(positions, triangles, r).is_empty()
}

/// Welds vertices by exact position: (welded id of each vertex, first vertex
/// of each welded id). Ids follow first occurrence, so the result does not
/// depend on hashing.
pub(crate) fn weld(positions: &[[f32; 3]]) -> (Vec<u32>, Vec<u32>) {
    let mut gw = Vec::with_capacity(positions.len());
    let mut wrep: Vec<u32> = Vec::new();
    let mut map: FxHashMap<[u32; 3], u32> = FxHashMap::default();
    for (i, p) in positions.iter().enumerate() {
        let key = p.map(|x| if x == 0.0 { 0 } else { x.to_bits() });
        let id = *map.entry(key).or_insert_with(|| {
            wrep.push(i as u32);
            (wrep.len() - 1) as u32
        });
        gw.push(id);
    }
    (gw, wrep)
}

fn min_angle_w(t: &[u32; 3], p: &[[f64; 3]]) -> f64 {
    let q = t.map(|i| p[i as usize]);
    let mut m = f64::INFINITY;
    for k in 0..3 {
        let (o, a, b) = (q[k], q[(k + 1) % 3], q[(k + 2) % 3]);
        let u = [a[0] - o[0], a[1] - o[1], a[2] - o[2]];
        let v = [b[0] - o[0], b[1] - o[1], b[2] - o[2]];
        let c = ndot(u, v) / (ndot(u, u).sqrt() * ndot(v, v).sqrt()).max(1e-300);
        m = m.min(c.clamp(-1.0, 1.0).acos());
    }
    m
}

/// Index j of the longest edge (t[j], t[j+1]); ties by edge key.
fn longest(t: &[u32; 3], p: &[[f64; 3]]) -> usize {
    let l = |j: usize| {
        let (a, b) = (p[t[j] as usize], p[t[(j + 1) % 3] as usize]);
        (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)
    };
    (0..3)
        .max_by(|&x, &y| {
            l(x).total_cmp(&l(y))
                .then(ekey(t[y], t[(y + 1) % 3]).cmp(&ekey(t[x], t[(x + 1) % 3])))
        })
        .expect("three edges")
}

fn degenerate(t: &[u32; 3]) -> bool {
    t[0] == t[1] || t[1] == t[2] || t[0] == t[2]
}

/// Welded triangle topology: per-vertex ordered 1-rings for the butterfly.
struct Topo {
    /// For vertex v: list of (x, y) for each incident triangle (v, x, y) in winding order.
    fans: Vec<Vec<(u32, u32)>>,
}

impl Topo {
    fn new(nv: usize, tris: &[[u32; 3]]) -> Self {
        let mut fans: Vec<Vec<(u32, u32)>> = vec![Vec::new(); nv];
        for t in tris {
            if degenerate(t) {
                continue;
            }
            for j in 0..3 {
                fans[t[j] as usize].push((t[(j + 1) % 3], t[(j + 2) % 3]));
            }
        }
        Topo { fans }
    }

    /// Ordered closed ring of `v` starting at `start`, or None (boundary,
    /// non-manifold or inconsistent winding).
    fn ring(&self, v: u32, start: u32) -> Option<Vec<u32>> {
        let fan = &self.fans[v as usize];
        let k = fan.len();
        if k < 3 {
            return None;
        }
        let mut ring = Vec::with_capacity(k);
        let mut cur = start;
        for _ in 0..k {
            ring.push(cur);
            let mut next = None;
            for &(x, y) in fan {
                if x == cur {
                    if next.is_some() {
                        return None;
                    }
                    next = Some(y);
                }
            }
            cur = next?;
        }
        if cur != start {
            return None;
        }
        let mut s = ring.clone();
        s.sort_unstable();
        s.dedup();
        if s.len() != k {
            return None;
        }
        Some(ring)
    }

    /// Butterfly stencil for the edge (a, b) over welded vertices.
    fn butterfly(&self, a: u32, b: u32, p: &[[f64; 3]]) -> Vec<(u32, f64)> {
        let mid = vec![(a, 0.5), (b, 0.5)];
        let (Some(ra), Some(rb)) = (self.ring(a, b), self.ring(b, a)) else {
            return mid;
        };
        // Creases (the lips meeting, a folded decimated slit): the smooth
        // surface assumption fails, keep the edge straight.
        let pa = p[a as usize];
        let sub3 = |x: [f64; 3], y: [f64; 3]| [x[0] - y[0], x[1] - y[1], x[2] - y[2]];
        let cr = |x: [f64; 3], y: [f64; 3]| {
            [
                x[1] * y[2] - x[2] * y[1],
                x[2] * y[0] - x[0] * y[2],
                x[0] * y[1] - x[1] * y[0],
            ]
        };
        let eb = sub3(p[b as usize], pa);
        let n1 = cr(eb, sub3(p[ra[1] as usize], pa));
        let n2 = cr(sub3(p[ra[ra.len() - 1] as usize], pa), eb);
        let (l1, l2) = (ndot(n1, n1).sqrt(), ndot(n2, n2).sqrt());
        if l1 == 0.0 || l2 == 0.0 || ndot(n1, n2) / (l1 * l2) < CREASE_COS {
            return mid;
        }
        let (ka, kb) = (ra.len(), rb.len());
        let mut st: BTreeMap<u32, f64> = BTreeMap::new();
        let mut add = |v: u32, w: f64| *st.entry(v).or_insert(0.0) += w;
        if ka == 6 && kb == 6 {
            // 8-point butterfly: a, b 1/2; the two shared neighbours 1/8; the four wings -1/16.
            add(a, 0.5);
            add(b, 0.5);
            add(ra[1], 0.125);
            add(ra[5], 0.125);
            add(ra[2], -0.0625);
            add(ra[4], -0.0625);
            add(rb[2], -0.0625);
            add(rb[4], -0.0625);
        } else if ka != 6 && kb != 6 {
            for (v, w) in extraordinary(a, &ra) {
                add(v, 0.5 * w);
            }
            for (v, w) in extraordinary(b, &rb) {
                add(v, 0.5 * w);
            }
        } else if ka != 6 {
            for (v, w) in extraordinary(a, &ra) {
                add(v, w);
            }
        } else {
            for (v, w) in extraordinary(b, &rb) {
                add(v, w);
            }
        }
        let st: Vec<(u32, f64)> = st.into_iter().filter(|x| x.1 != 0.0).collect();
        // Overshoot guard: the new point stays within a fraction of the edge
        // length from the midpoint.
        let mut q = [0f64; 3];
        for &(v, w) in &st {
            for d in 0..3 {
                q[d] += w * p[v as usize][d];
            }
        }
        let m = [0, 1, 2].map(|d| 0.5 * (pa[d] + p[b as usize][d]));
        let off = sub3(q, m);
        if ndot(off, off) > (MAX_OFFSET * MAX_OFFSET) * ndot(eb, eb) {
            return mid;
        }
        st
    }
}

/// Edges whose faces meet at more than 60 degrees are creases (midpoint).
const CREASE_COS: f64 = 0.5;
/// Largest butterfly offset from the midpoint, as a fraction of edge length.
const MAX_OFFSET: f64 = 0.2;

/// Zorin–Schröder–Sweldens stencil around an extraordinary vertex `c` of
/// valence `k = ring.len()`, with `ring[0]` the other end of the edge.
fn extraordinary(c: u32, ring: &[u32]) -> Vec<(u32, f64)> {
    let k = ring.len();
    let mut out = vec![(c, 0.75)];
    match k {
        3 => {
            out.push((ring[0], 5.0 / 12.0));
            out.push((ring[1], -1.0 / 12.0));
            out.push((ring[2], -1.0 / 12.0));
        }
        4 => {
            out.push((ring[0], 3.0 / 8.0));
            out.push((ring[2], -1.0 / 8.0));
        }
        _ => {
            let kf = k as f64;
            for (j, &v) in ring.iter().enumerate() {
                let t = 2.0 * std::f64::consts::PI * j as f64 / kf;
                let s = (0.25 + t.cos() + 0.5 * (2.0 * t).cos()) / kf;
                out.push((v, s));
            }
        }
    }
    out
}

/// Sparse per-vertex deltas of one morph target channel (POSITION or NORMAL),
/// glTF sparse-accessor style: sorted vertex indices and their values.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SparseDeltas {
    /// Vertex indices, strictly increasing.
    pub indices: Vec<u32>,
    /// One delta per index.
    pub values: Vec<[f32; 3]>,
}

impl SparseDeltas {
    /// From a dense list, keeping entries that are not exactly zero.
    pub fn from_dense(d: &[[f32; 3]]) -> Self {
        let mut s = SparseDeltas::default();
        for (i, v) in d.iter().enumerate() {
            if v.iter().any(|&x| x != 0.0) {
                s.indices.push(i as u32);
                s.values.push(*v);
            }
        }
        s
    }

    /// Dense list of `n` deltas.
    pub fn to_dense(&self, n: usize) -> Vec<[f32; 3]> {
        let mut d = vec![[0.0; 3]; n];
        for (&i, v) in self.indices.iter().zip(&self.values) {
            if (i as usize) < n {
                d[i as usize] = *v;
            }
        }
        d
    }
}

/// How [`retarget_morphs`] computes deltas for new vertices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MorphTransfer {
    /// Edge-midpoint interpolation of the parents' deltas (the baseline).
    Linear,
    /// The same butterfly stencil that placed the vertex: the deformed refined
    /// mesh equals the refinement of the deformed coarse mesh. Overshoots
    /// where a delta field changes sharply between neighbours (the lip line
    /// under jaw open).
    Smooth,
    /// Linear base plus the vertex's detail (its butterfly offset from the
    /// linear base) carried by the deformation gradient of the coarse
    /// triangle(s) it lies in (Sumner & Popović 2004, deformation gradients
    /// with the scaled-normal fourth vertex; detail in local frames as in
    /// multiresolution editing, Zorin, Schröder & Sweldens 1997). No
    /// negative weights on deltas, so no overshoot; the offset turns and
    /// stretches with the surface.
    Frames,
    /// [`Frames`](MorphTransfer::Frames), then the new vertices relaxed in
    /// each target's deformed shape ([`relax_new_deltas`]): where a target
    /// crushes the coarse triangles (a lip corner at jaw open), the new
    /// vertices spread out over the deformed surface instead of riding the
    /// crushed parents. Old vertices are never changed.
    Relaxed,
}

/// Iterations [`MorphTransfer::Relaxed`] uses.
pub const RELAX_ITERATIONS: usize = 12;

/// Relaxes the new vertices of every target in its deformed shape: each new
/// vertex (welded across seams) moves along the deformed tangent plane until
/// the tangential part of its deformed uniform Laplacian matches the rest
/// one, so the target keeps the rest mesh's local vertex distribution
/// (Laplacian surface editing, Sorkine et al. 2004, with tangential freedom
/// only, as in tangential smoothing for remeshing, Botsch & Kobbelt 2004).
/// The rest Laplacian is first carried by the neighbourhood's best rotation
/// and uniform scale (polar decomposition, Higham 1986), so rigid and
/// uniformly scaled motion is kept and only anisotropic crushing relaxes.
/// Old vertices are fixed, so their deltas stay byte-identical; a target
/// that does not move a new vertex's neighbourhood leaves it unchanged.
/// Deterministic (Jacobi steps in index order).
pub fn relax_new_deltas(refined: &Refined, morphs: &mut [SparseDeltas], iterations: usize) {
    let pos = &refined.positions;
    let n = pos.len();
    let num_old = refined.parent_map.num_old;
    if n == num_old || iterations == 0 {
        return;
    }
    // Weld by exact position.
    let mut key: FxHashMap<[u32; 3], u32> = FxHashMap::default();
    let mut gid = vec![0u32; n];
    let mut rep_of: Vec<u32> = Vec::new();
    for (i, p) in pos.iter().enumerate() {
        let next = rep_of.len() as u32;
        let g = *key.entry(p.map(f32::to_bits)).or_insert(next);
        if g == next {
            rep_of.push(i as u32);
        }
        gid[i] = g;
    }
    let ng = rep_of.len();
    let mut nb: Vec<Vec<u32>> = vec![Vec::new(); ng];
    let mut tri_of: Vec<Vec<u32>> = vec![Vec::new(); ng];
    for (f, t) in refined.triangles.iter().enumerate() {
        let g = t.map(|i| gid[i as usize]);
        for j in 0..3 {
            nb[g[j] as usize].push(g[(j + 1) % 3]);
            nb[g[j] as usize].push(g[(j + 2) % 3]);
            tri_of[g[j] as usize].push(f as u32);
        }
    }
    for v in nb.iter_mut() {
        v.sort_unstable();
        v.dedup();
    }
    // Groups of new vertices only are free.
    let mut free = vec![true; ng];
    for &g in &gid[..num_old] {
        free[g as usize] = false;
    }
    let free_list: Vec<usize> = (0..ng).filter(|&g| free[g] && !nb[g].is_empty()).collect();
    let rest: Vec<[f64; 3]> = rep_of.iter().map(|&i| pos[i as usize].map(|x| x as f64)).collect();
    let lap = |p: &[[f64; 3]], g: usize| -> [f64; 3] {
        let k = nb[g].len() as f64;
        let mut a = [0f64; 3];
        for &h in &nb[g] {
            for d in 0..3 {
                a[d] += p[h as usize][d] / k;
            }
        }
        [a[0] - p[g][0], a[1] - p[g][1], a[2] - p[g][2]]
    };
    let rest_lap: Vec<[f64; 3]> = free_list.iter().map(|&g| lap(&rest, g)).collect();
    for m in morphs.iter_mut() {
        let mut dg = vec![[0f64; 3]; ng];
        let mut moved = vec![false; ng];
        for (&i, v) in m.indices.iter().zip(&m.values) {
            let g = gid[i as usize] as usize;
            if v.iter().any(|&x| x != 0.0) {
                dg[g] = v.map(|x| x as f64);
                moved[g] = true;
            }
        }
        let active: Vec<usize> = (0..free_list.len())
            .filter(|&k| {
                let g = free_list[k];
                moved[g] || nb[g].iter().any(|&h| moved[h as usize])
            })
            .collect();
        if active.is_empty() {
            continue;
        }
        let mut p: Vec<[f64; 3]> =
            (0..ng).map(|g| [rest[g][0] + dg[g][0], rest[g][1] + dg[g][1], rest[g][2] + dg[g][2]]).collect();
        // Target Laplacian per active vertex: the rest one carried by the
        // neighbourhood's best similarity (rotation and uniform scale), so a
        // rigid or uniformly scaled neighbourhood is left as it is and only
        // the anisotropic part (the crushing) is relaxed.
        let normal_at = |q: &[[f64; 3]], g: usize| -> [f64; 3] {
            let mut nrm = [0f64; 3];
            for &f in &tri_of[g] {
                let t = refined.triangles[f as usize].map(|i| gid[i as usize] as usize);
                let (a, b, c) = (q[t[0]], q[t[1]], q[t[2]]);
                let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                let w = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                nrm[0] += u[1] * w[2] - u[2] * w[1];
                nrm[1] += u[2] * w[0] - u[0] * w[2];
                nrm[2] += u[0] * w[1] - u[1] * w[0];
            }
            let l = (nrm[0] * nrm[0] + nrm[1] * nrm[1] + nrm[2] * nrm[2]).sqrt();
            if l > 0.0 { [nrm[0] / l, nrm[1] / l, nrm[2] / l] } else { [0.0; 3] }
        };
        let target: Vec<[f64; 3]> = active
            .iter()
            .map(|&k| {
                let g = free_list[k];
                let (mut sr, mut sd) = (0f64, 0f64);
                let mut m = [[0f64; 3]; 3];
                for &h in &nb[g] {
                    let h = h as usize;
                    let er = [rest[h][0] - rest[g][0], rest[h][1] - rest[g][1], rest[h][2] - rest[g][2]];
                    let ed = [p[h][0] - p[g][0], p[h][1] - p[g][1], p[h][2] - p[g][2]];
                    sr += er[0] * er[0] + er[1] * er[1] + er[2] * er[2];
                    sd += ed[0] * ed[0] + ed[1] * ed[1] + ed[2] * ed[2];
                    for a in 0..3 {
                        for b in 0..3 {
                            m[a][b] += ed[a] * er[b];
                        }
                    }
                }
                let sc = if sr > 0.0 { (sd / sr).sqrt() } else { 1.0 };
                let (nr, nd) = (normal_at(&rest, g), normal_at(&p, g));
                let l2 = sc * sr / nb[g].len().max(1) as f64;
                for a in 0..3 {
                    for b in 0..3 {
                        m[a][b] += l2 * nd[a] * nr[b];
                    }
                }
                let r = polar_rotation(m);
                let rl = rest_lap[k];
                let mut t = [0f64; 3];
                for a in 0..3 {
                    t[a] = sc * (r[a][0] * rl[0] + r[a][1] * rl[1] + r[a][2] * rl[2]);
                }
                t
            })
            .collect();
        let mut step = Vec::with_capacity(active.len());
        for _ in 0..iterations {
            step.clear();
            for (ai, &k) in active.iter().enumerate() {
                let g = free_list[k];
                let mut nrm = [0f64; 3];
                for &f in &tri_of[g] {
                    let t = refined.triangles[f as usize].map(|i| gid[i as usize] as usize);
                    let (a, b, c) = (p[t[0]], p[t[1]], p[t[2]]);
                    let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                    let w = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                    nrm[0] += u[1] * w[2] - u[2] * w[1];
                    nrm[1] += u[2] * w[0] - u[0] * w[2];
                    nrm[2] += u[0] * w[1] - u[1] * w[0];
                }
                let nl = (nrm[0] * nrm[0] + nrm[1] * nrm[1] + nrm[2] * nrm[2]).sqrt();
                let l = lap(&p, g);
                let r = target[ai];
                let mut mv = [l[0] - r[0], l[1] - r[1], l[2] - r[2]];
                if nl > 0.0 {
                    let nn = [nrm[0] / nl, nrm[1] / nl, nrm[2] / nl];
                    let dn = mv[0] * nn[0] + mv[1] * nn[1] + mv[2] * nn[2];
                    for d in 0..3 {
                        mv[d] -= dn * nn[d];
                    }
                }
                step.push((g, mv));
            }
            for &(g, mv) in &step {
                for d in 0..3 {
                    p[g][d] += 0.5 * mv[d];
                }
            }
        }
        let mut is_active = vec![false; ng];
        for &k in &active {
            is_active[free_list[k]] = true;
        }
        let mut dense = m.to_dense(n);
        for (i, slot) in dense.iter_mut().enumerate().skip(num_old) {
            let g = gid[i] as usize;
            if is_active[g] {
                *slot = [
                    (p[g][0] - rest[g][0]) as f32,
                    (p[g][1] - rest[g][1]) as f32,
                    (p[g][2] - rest[g][2]) as f32,
                ];
            }
        }
        *m = SparseDeltas::from_dense(&dense);
    }
}

/// Rotation factor of a 3x3 matrix's polar decomposition (Higham's Newton
/// iteration); identity when it is singular or a reflection.
fn polar_rotation(m: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    const I: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let det = |x: &[[f64; 3]; 3]| {
        x[0][0] * (x[1][1] * x[2][2] - x[1][2] * x[2][1]) - x[0][1] * (x[1][0] * x[2][2] - x[1][2] * x[2][0])
            + x[0][2] * (x[1][0] * x[2][1] - x[1][1] * x[2][0])
    };
    let nrm = m.iter().flatten().map(|v| v * v).sum::<f64>().sqrt();
    if nrm <= 0.0 {
        return I;
    }
    let mut x = m.map(|r| r.map(|v| v / nrm));
    if det(&x) <= 1e-12 {
        return I;
    }
    for _ in 0..20 {
        let d = det(&x);
        if d.abs() < 1e-300 {
            return I;
        }
        // inverse transpose = cofactor / det
        let c = |a: usize, b: usize| {
            let (r0, r1) = ((a + 1) % 3, (a + 2) % 3);
            let (c0, c1) = ((b + 1) % 3, (b + 2) % 3);
            x[r0][c0] * x[r1][c1] - x[r0][c1] * x[r1][c0]
        };
        let mut nx = [[0f64; 3]; 3];
        for a in 0..3 {
            for b in 0..3 {
                nx[a][b] = 0.5 * (x[a][b] + c(a, b) / d);
            }
        }
        x = nx;
    }
    x
}

fn deformation_frame(p: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let e1 = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
    let e2 = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
    let c = [
        e1[1] * e2[2] - e1[2] * e2[1],
        e1[2] * e2[0] - e1[0] * e2[2],
        e1[0] * e2[1] - e1[1] * e2[0],
    ];
    let l = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt().sqrt().max(1e-30);
    [e1, e2, c.map(|x| x / l)]
}

/// Solves [e1 e2 e3] x = d (columns), Cramer's rule.
fn solve3(m: [[f64; 3]; 3], d: [f64; 3]) -> Option<[f64; 3]> {
    let det = |a: [f64; 3], b: [f64; 3], c: [f64; 3]| {
        a[0] * (b[1] * c[2] - b[2] * c[1]) - b[0] * (a[1] * c[2] - a[2] * c[1])
            + c[0] * (a[1] * b[2] - a[2] * b[1])
    };
    let dd = det(m[0], m[1], m[2]);
    if dd.abs() < 1e-300 {
        return None;
    }
    Some([
        det(d, m[1], m[2]) / dd,
        det(m[0], d, m[2]) / dd,
        det(m[0], m[1], d) / dd,
    ])
}

/// Morph deltas on the refined mesh: old entries unchanged, new vertices'
/// deltas from `mode`, appended in index order. New entries that come out
/// exactly zero are left out (sparse stays sparse). `old_positions` and
/// `old_triangles` are the mesh that was refined (used by
/// [`MorphTransfer::Frames`]).
pub fn retarget_morphs(
    old_positions: &[[f32; 3]],
    old_triangles: &[[u32; 3]],
    refined: &Refined,
    morphs: &[SparseDeltas],
    mode: MorphTransfer,
) -> Vec<SparseDeltas> {
    if mode == MorphTransfer::Relaxed {
        let mut m = retarget_morphs(old_positions, old_triangles, refined, morphs, MorphTransfer::Frames);
        relax_new_deltas(refined, &mut m, RELAX_ITERATIONS);
        return m;
    }
    let map = &refined.parent_map;
    let n = map.num_old;
    let st = match mode {
        MorphTransfer::Smooth => &map.smooth,
        _ => &map.linear,
    };
    // Frames: support triangles and rest details per new vertex.
    let mut supp: Vec<Vec<u32>> = Vec::new();
    let mut detail: Vec<[f64; 3]> = Vec::new();
    if mode == MorphTransfer::Frames {
        let mut by_edge: FxHashMap<(u32, u32), Vec<u32>> = FxHashMap::default();
        let mut by_tri: FxHashMap<[u32; 3], u32> = FxHashMap::default();
        for (i, t) in old_triangles.iter().enumerate() {
            for j in 0..3 {
                by_edge
                    .entry(ekey(t[j], t[(j + 1) % 3]))
                    .or_default()
                    .push(i as u32);
            }
            let mut k = *t;
            k.sort_unstable();
            by_tri.entry(k).or_insert(i as u32);
        }
        for r in 0..map.linear.len() {
            let (ix, w) = map.linear.row(r);
            let s: Vec<u32> = match ix.len() {
                2 => by_edge.get(&ekey(ix[0], ix[1])).cloned().unwrap_or_default(),
                3 => by_tri.get(&[ix[0], ix[1], ix[2]]).map(|&t| vec![t]).unwrap_or_default(),
                _ => Vec::new(),
            };
            let mut base = [0f64; 3];
            for (&j, &c) in ix.iter().zip(w) {
                for d in 0..3 {
                    base[d] += c * old_positions[j as usize][d] as f64;
                }
            }
            let p = refined.positions[n + r];
            detail.push([0, 1, 2].map(|d| p[d] as f64 - base[d]));
            supp.push(s);
        }
    }
    let child_tris: Vec<u32> = if mode == MorphTransfer::Frames {
        (0..refined.triangles.len() as u32)
            .filter(|&t| refined.triangles[t as usize].iter().any(|&v| v as usize >= n))
            .collect()
    } else {
        Vec::new()
    };
    let mut dense: Vec<[f32; 3]> = vec![[0.0; 3]; n];
    let mut nz = vec![false; n];
    morphs
        .iter()
        .map(|m| {
            let keep: Vec<(u32, [f32; 3])> = m
                .indices
                .iter()
                .zip(&m.values)
                .filter(|(&i, _)| (i as usize) < n)
                .map(|(&i, &v)| (i, v))
                .collect();
            for &(i, v) in &keep {
                dense[i as usize] = v;
                nz[i as usize] = true;
            }
            let mut out = SparseDeltas {
                indices: keep.iter().map(|x| x.0).collect(),
                values: keep.iter().map(|x| x.1).collect(),
            };
            for r in 0..st.len() {
                let (ix, w) = st.row(r);
                let frames = mode == MorphTransfer::Frames
                    && supp[r]
                        .iter()
                        .any(|&t| old_triangles[t as usize].iter().any(|&j| nz[j as usize]));
                if !frames && !ix.iter().any(|&j| nz[j as usize]) {
                    continue;
                }
                let mut acc = [0f64; 3];
                for (&j, &c) in ix.iter().zip(w) {
                    let v = dense[j as usize];
                    for d in 0..3 {
                        acc[d] += c * v[d] as f64;
                    }
                }
                if frames {
                    let dt = detail[r];
                    let mut add = [0f64; 3];
                    let mut cnt = 0.0;
                    for &t in &supp[r] {
                        let tv = old_triangles[t as usize];
                        let rest = tv.map(|j| old_positions[j as usize].map(|x| x as f64));
                        let def = tv.map(|j| {
                            let (p, q) = (old_positions[j as usize], dense[j as usize]);
                            [0, 1, 2].map(|d| p[d] as f64 + q[d] as f64)
                        });
                        let (fr, fd) = (deformation_frame(rest), deformation_frame(def));
                        if let Some(x) = solve3(fr, dt) {
                            for d in 0..3 {
                                add[d] += x[0] * fd[0][d] + x[1] * fd[1][d] + x[2] * fd[2][d]
                                    - dt[d];
                            }
                            cnt += 1.0;
                        }
                    }
                    if cnt > 0.0 {
                        for d in 0..3 {
                            acc[d] += add[d] / cnt;
                        }
                    }
                }
                let v = acc.map(|x| x as f32);
                if v.iter().any(|&x| x != 0.0) {
                    out.indices.push((n + r) as u32);
                    out.values.push(v);
                }
            }
            if mode == MorphTransfer::Frames {
                out = guard_flips(old_positions, old_triangles, refined, &dense, &child_tris, out);
            }
            for &(i, _) in &keep {
                dense[i as usize] = [0.0; 3];
                nz[i as usize] = false;
            }
            out
        })
        .collect()
}

/// Flip guard for [`MorphTransfer::Frames`]: a new triangle whose deformed
/// normal turns against the deformed normal of the original triangle it came
/// from gets its new vertices put back on the deformed coarse triangles
/// (linear base, no detail), which cannot fold relative to the parent.
fn guard_flips(
    old_positions: &[[f32; 3]],
    old_triangles: &[[u32; 3]],
    refined: &Refined,
    dense_old: &[[f32; 3]],
    child_tris: &[u32],
    out: SparseDeltas,
) -> SparseDeltas {
    let map = &refined.parent_map;
    let n = map.num_old;
    let nall = refined.positions.len();
    let mut full = out.to_dense(nall);
    let def_old: Vec<[f32; 3]> = (0..n)
        .map(|i| [0, 1, 2].map(|d| old_positions[i][d] + dense_old[i][d]))
        .collect();
    let mut fixed = vec![false; nall - n];
    let mut changed = false;
    for _ in 0..4 {
        let mut bad: Vec<u32> = Vec::new();
        for wgt in [0.5f32, 1.0] {
            let def: Vec<[f32; 3]> = (0..nall)
                .map(|i| [0, 1, 2].map(|d| refined.positions[i][d] + wgt * full[i][d]))
                .collect();
            let defo: Vec<[f32; 3]> = (0..n)
                .map(|i| [0, 1, 2].map(|d| old_positions[i][d] + wgt * dense_old[i][d]))
                .collect();
            for &ti in child_tris {
                let t = refined.triangles[ti as usize];
                let src = old_triangles[refined.source[ti as usize] as usize];
                let nc = tnormal(&def, t);
                let np = tnormal(&defo, src);
                let parent_ok = ndot(np, tnormal(old_positions, src)) > 0.0;
                let against_parent = ndot(nc, np) <= 0.0;
                let against_rest = parent_ok && ndot(nc, tnormal(&refined.positions, t)) <= 0.0;
                if against_parent || against_rest {
                    bad.extend(t.iter().copied().filter(|&v| v as usize >= n && !fixed[v as usize - n]));
                }
            }
        }
        if bad.is_empty() {
            break;
        }
        bad.sort_unstable();
        bad.dedup();
        for v in bad {
            let r = v as usize - n;
            fixed[r] = true;
            let (ix, w) = map.linear.row(r);
            let mut q = [0f64; 3];
            for (&j, &c) in ix.iter().zip(w) {
                for d in 0..3 {
                    q[d] += c * def_old[j as usize][d] as f64;
                }
            }
            full[v as usize] = [0, 1, 2].map(|d| (q[d] - refined.positions[v as usize][d] as f64) as f32);
            changed = true;
        }
    }
    if !changed {
        return out;
    }
    let mut res = SparseDeltas::default();
    for (&i, &v) in out.indices.iter().zip(&out.values) {
        if (i as usize) < n {
            res.indices.push(i);
            res.values.push(v);
        }
    }
    for i in n..nall {
        if full[i].iter().any(|&x| x != 0.0) {
            res.indices.push(i as u32);
            res.values.push(full[i]);
        }
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A closed octahedron-subdivided sphere-ish mesh: an icosahedron.
    fn icosahedron() -> (Vec<[f32; 3]>, Vec<[u32; 3]>) {
        let t = (1.0 + 5f32.sqrt()) / 2.0;
        let p = vec![
            [-1.0, t, 0.0],
            [1.0, t, 0.0],
            [-1.0, -t, 0.0],
            [1.0, -t, 0.0],
            [0.0, -1.0, t],
            [0.0, 1.0, t],
            [0.0, -1.0, -t],
            [0.0, 1.0, -t],
            [t, 0.0, -1.0],
            [t, 0.0, 1.0],
            [-t, 0.0, -1.0],
            [-t, 0.0, 1.0],
        ];
        let f = vec![
            [0, 11, 5],
            [0, 5, 1],
            [0, 1, 7],
            [0, 7, 10],
            [0, 10, 11],
            [1, 5, 9],
            [5, 11, 4],
            [11, 10, 2],
            [10, 7, 6],
            [7, 1, 8],
            [3, 9, 4],
            [3, 4, 2],
            [3, 2, 6],
            [3, 6, 8],
            [3, 8, 9],
            [4, 9, 5],
            [2, 4, 11],
            [6, 2, 10],
            [8, 6, 7],
            [9, 8, 1],
        ];
        (p, f)
    }

    fn check_closed(tris: &[[u32; 3]]) {
        let mut e: BTreeMap<(u32, u32), i32> = BTreeMap::new();
        for t in tris {
            for j in 0..3 {
                *e.entry((t[j], t[(j + 1) % 3])).or_insert(0) += 1;
            }
        }
        for (&(a, b), &c) in &e {
            assert_eq!(c, 1, "edge {a}-{b} used {c} times");
            assert_eq!(e.get(&(b, a)), Some(&1), "edge {a}-{b} has no twin");
        }
    }

    #[test]
    fn untouched_mesh_is_identity() {
        let (p, f) = icosahedron();
        let r = refine_region(&p, &f, &vec![0; p.len()], &RefineOptions::default()).unwrap();
        assert_eq!(r.triangles, f);
        assert_eq!(r.positions, p);
        assert_eq!(r.parent_map.num_new(), 0);
    }

    #[test]
    fn local_refinement_is_conforming_and_keeps_old_vertices() {
        let (p, f) = icosahedron();
        let mut lv = vec![0u8; p.len()];
        lv[0] = 2;
        let r = refine_region(&p, &f, &lv, &RefineOptions::default()).unwrap();
        check_closed(&r.triangles);
        assert_eq!(&r.positions[..p.len()], &p[..]);
        assert!(r.parent_map.num_new() > 0);
        // Untouched triangles stay in their slot.
        for (i, t) in f.iter().enumerate() {
            if !t.contains(&0) && r.source[i] == i as u32 {
                let touched = r.source[f.len()..].contains(&(i as u32));
                if !touched {
                    assert_eq!(r.triangles[i], *t);
                }
            }
        }
        // Linear rows are convex and sum to 1; smooth rows sum to 1.
        let pm = &r.parent_map;
        for i in 0..pm.num_new() {
            let (_, w) = pm.linear.row(i);
            assert!(w.iter().all(|&x| x > 0.0));
            assert!((w.iter().sum::<f64>() - 1.0).abs() < 1e-12);
            let (_, w) = pm.smooth.row(i);
            assert!((w.iter().sum::<f64>() - 1.0).abs() < 1e-12);
        }
        // Positions equal the smooth stencil applied to the old positions.
        let again = pm.apply_smooth(&p);
        for (a, b) in again.iter().zip(&r.positions[p.len()..]) {
            for d in 0..3 {
                assert!((a[d] - b[d]).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn smooth_retarget_commutes_with_refinement() {
        let (p, f) = icosahedron();
        // Uniform level: every triangle red, so no closure (whose longest-edge
        // tie-breaks could differ between the two meshes).
        let lv = vec![1u8; p.len()];
        let no_flip = RefineOptions { flip: false, ..RefineOptions::default() };
        let r = refine_region(&p, &f, &lv, &no_flip).unwrap();
        // A morph: shift and twist.
        let d: Vec<[f32; 3]> = p
            .iter()
            // Small enough that the crease/overshoot guards decide the same
            // way on the deformed mesh (they are the only non-linear part).
            .map(|q| [0.01 * q[1], -0.005 * q[0], 0.002 * q[2] * q[2]])
            .collect();
        let m = retarget_morphs(
            &p,
            &f,
            &r,
            &[SparseDeltas::from_dense(&d)],
            MorphTransfer::Smooth,
        );
        let deformed: Vec<[f32; 3]> = p
            .iter()
            .zip(&d)
            .map(|(a, b)| [a[0] + b[0], a[1] + b[1], a[2] + b[2]])
            .collect();
        let r2 = refine_region(&deformed, &f, &lv, &RefineOptions { flip: false, ..RefineOptions::default() }).unwrap();
        let dd = m[0].to_dense(r.positions.len());
        for i in 0..r.positions.len() {
            for k in 0..3 {
                let got = r.positions[i][k] + dd[i][k];
                assert!((got - r2.positions[i][k]).abs() < 1e-5, "vertex {i}");
            }
        }
    }

    #[test]
    fn seams_split_without_cracks() {
        // Two triangles sharing an edge, but with the shared edge's vertices
        // duplicated (a UV seam).
        let p = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 1.0, 0.0],
        ];
        let f = vec![[0, 1, 2], [3, 5, 4]];
        let r = refine_region(&p, &f, &[1; 6], &RefineOptions::default()).unwrap();
        // The shared edge gets two new vertices (one per side) at the same place.
        let pm = &r.parent_map;
        let seam: Vec<usize> = (0..pm.num_new())
            .filter(|&i| {
                let q = r.positions[6 + i];
                (q[0] - 0.5).abs() < 1e-6 && (q[1] - 0.5).abs() < 1e-6
            })
            .collect();
        assert_eq!(seam.len(), 2);
        assert_eq!(r.triangles.len(), 8);
    }

    #[test]
    fn skin_weights_are_normalised_and_from_parents() {
        let (p, f) = icosahedron();
        let r = refine_region(&p, &f, &[1; 12], &RefineOptions::default()).unwrap();
        let joints: Vec<[u16; 4]> = (0..12).map(|i| [i as u16 % 3, 5, 0, 0]).collect();
        let weights: Vec<[f32; 4]> = (0..12).map(|_| [0.75, 0.25, 0.0, 0.0]).collect();
        let (j, w) = r.parent_map.apply_skin(&joints, &weights);
        for (jj, ww) in j.iter().zip(&w) {
            assert!((ww.iter().sum::<f32>() - 1.0).abs() < 1e-5);
            for k in 0..4 {
                if ww[k] > 0.0 {
                    assert!(jj[k] < 3 || jj[k] == 5);
                }
            }
        }
    }

    #[test]
    fn frames_follow_rigid_motion() {
        // A rigid rotation: Frames must reproduce it exactly on new vertices.
        let (p, f) = icosahedron();
        let mut lv = vec![0u8; p.len()];
        lv[0] = 1;
        let r = refine_region(&p, &f, &lv, &RefineOptions::default()).unwrap();
        let (s, c) = 0.5f32.sin_cos();
        let rot = |q: [f32; 3]| [c * q[0] - s * q[1], s * q[0] + c * q[1], q[2]];
        let d: Vec<[f32; 3]> = p.iter().map(|&q| { let x = rot(q); [x[0] - q[0], x[1] - q[1], x[2] - q[2]] }).collect();
        let m = retarget_morphs(&p, &f, &r, &[SparseDeltas::from_dense(&d)], MorphTransfer::Frames);
        let dd = m[0].to_dense(r.positions.len());
        for i in p.len()..r.positions.len() {
            let want = rot(r.positions[i]);
            for k in 0..3 {
                assert!((r.positions[i][k] + dd[i][k] - want[k]).abs() < 1e-4, "vertex {i}");
            }
        }
    }

    #[test]
    fn relaxed_keeps_similarity_motion_and_old_deltas() {
        // Rotation plus uniform scale: Relaxed must match Frames (nothing to
        // relax); old vertices' deltas are untouched.
        let (p, f) = icosahedron();
        let mut lv = vec![0u8; p.len()];
        lv[0] = 1;
        let r = refine_region(&p, &f, &lv, &RefineOptions::default()).unwrap();
        let (s, c) = 0.4f32.sin_cos();
        let sim = |q: [f32; 3]| [1.2 * (c * q[0] - s * q[2]), 1.2 * q[1], 1.2 * (s * q[0] + c * q[2])];
        let d: Vec<[f32; 3]> = p.iter().map(|&q| { let x = sim(q); [x[0] - q[0], x[1] - q[1], x[2] - q[2]] }).collect();
        let sp = [SparseDeltas::from_dense(&d)];
        let a = retarget_morphs(&p, &f, &r, &sp, MorphTransfer::Frames)[0].to_dense(r.positions.len());
        let b = retarget_morphs(&p, &f, &r, &sp, MorphTransfer::Relaxed)[0].to_dense(r.positions.len());
        for i in 0..r.positions.len() {
            for k in 0..3 {
                if i < p.len() {
                    assert_eq!(a[i][k].to_bits(), b[i][k].to_bits(), "old vertex {i}");
                } else {
                    assert!((a[i][k] - b[i][k]).abs() < 2e-3, "vertex {i}: {} vs {}", a[i][k], b[i][k]);
                }
            }
        }
    }

    #[test]
    fn relaxed_spreads_crushed_vertices() {
        // Squash one side of the patch towards a line: relaxation must not
        // make the new vertices' triangles sharper than Frames does.
        let (p, f) = icosahedron();
        let mut lv = vec![0u8; p.len()];
        lv[0] = 1;
        let r = refine_region(&p, &f, &lv, &RefineOptions::default()).unwrap();
        let d: Vec<[f32; 3]> = p.iter().map(|&q| [0.0, -0.8 * q[1], 0.0]).collect();
        let sp = [SparseDeltas::from_dense(&d)];
        let minang = |m: &[SparseDeltas]| {
            let dd = m[0].to_dense(r.positions.len());
            let q: Vec<[f32; 3]> = r.positions.iter().zip(&dd).map(|(a, b)| [a[0] + b[0], a[1] + b[1], a[2] + b[2]]).collect();
            r.triangles
                .iter()
                .filter(|t| t.iter().any(|&v| v as usize >= p.len()))
                .map(|t| angles(&q, *t))
                .fold(f64::INFINITY, f64::min)
        };
        let fa = minang(&retarget_morphs(&p, &f, &r, &sp, MorphTransfer::Frames));
        let ra = minang(&retarget_morphs(&p, &f, &r, &sp, MorphTransfer::Relaxed));
        assert!(ra >= fa - 1e-6, "relaxed {ra} < frames {fa}");
    }

    #[test]
    fn protected_triangles_stay_whole_and_conforming() {
        let (p, f) = icosahedron();
        let lv = vec![1u8; p.len()];
        let mut protect = vec![false; f.len()];
        protect[0] = true;
        protect[7] = true;
        let r = refine_region_protected(&p, &f, &lv, &protect, &RefineOptions { flip: false, ..RefineOptions::default() }).unwrap();
        assert!(r.triangles.contains(&f[0]) && r.triangles.contains(&f[7]));
        assert!(r.added_triangles() > 0);
        // Closed and conforming: every edge used exactly twice, once each way.
        let mut e: std::collections::BTreeMap<(u32, u32), i32> = Default::default();
        for t in &r.triangles {
            for j in 0..3 {
                *e.entry((t[j], t[(j + 1) % 3])).or_default() += 1;
            }
        }
        for (&(a, b), &c) in &e {
            assert_eq!(c, 1, "edge {a}-{b}");
            assert_eq!(e.get(&(b, a)), Some(&1), "edge {a}-{b} has no twin");
        }
    }

    #[test]
    fn deterministic() {
        let (p, f) = icosahedron();
        let lv: Vec<u8> = (0..12).map(|i| (i % 3) as u8).collect();
        let a = refine_region(&p, &f, &lv, &RefineOptions::default()).unwrap();
        let b = refine_region(&p, &f, &lv, &RefineOptions::default()).unwrap();
        assert_eq!(a, b);
    }
}
