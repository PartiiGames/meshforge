//! Finding the mouth on a head mesh, and the refinement levels around it.
//!
//! The lips of a closed-mouth head touch: points on the upper and the lower
//! lip are a fraction of a millimetre apart in space but far apart on the
//! surface (the shortest path between them runs around the mouth cavity or
//! through the lip corner). [`detect_mouth`] finds those *contact* vertices
//! inside a hint ball: vertex pairs closer than `contact_eps` whose shortest
//! path along the edges is longer than `geodesic_ratio` times their distance
//! plus `geodesic_slack` (on a smooth sheet the ratio stays near 1; across a
//! fold it is large, also on decimated tiers where the cavity has few
//! vertices). The contact set traces the lip
//! line; its lateral ends are the lip corners. No vertex ids, landmark files
//! or skeleton are needed, so it works on every tier of a character
//! (different decimations, different vertex orders).
//!
//! [`mouth_levels`] turns that into per-vertex refinement levels for
//! [`refine_region`](super::refine_region), concentrated where the mouth
//! needs them: `corner_levels` within `corner_radius * width` of a corner
//! (the commissure, where the smile and open-jaw creases form) and
//! `roll_levels` on the inner lip roll (within `roll_radius * width` of the
//! lip line, on or behind it). The lips' outer surfaces are left alone.
//! [`refine_mouth`] scales both radii to fit a triangle budget.
//!
//! Decimated tiers keep too little of the slit to find it reliably; detect
//! on the full mesh and carry the landmarks over with [`Mouth::snap_to`].

use super::refine::weld;
use std::fmt;

/// Where to look for the mouth (bind pose).
#[derive(Clone, Debug)]
pub struct MouthHint {
    /// A point near the middle of the lip line.
    pub center: [f32; 3],
    /// Search radius around `center` (model units).
    pub radius: f32,
    /// Head up axis (unit).
    pub up: [f32; 3],
    /// Face forward axis (unit). `up x forward` is the character's left.
    pub forward: [f32; 3],
}

/// Detection and region settings.
#[derive(Clone, Debug)]
pub struct MouthOptions {
    /// Lip contact: vertex pairs closer than this (model units, default 4 mm in metres).
    pub contact_eps: f32,
    /// ... whose edge-path distance exceeds this ratio of their distance (default 3) ...
    pub geodesic_ratio: f32,
    /// ... plus this slack (model units, default 2 mm).
    pub geodesic_slack: f32,
    /// Inner-roll region radius as a fraction of the mouth width (default 0.10).
    pub roll_radius: f32,
    /// Corner region radius as a fraction of the mouth width (default 0.12).
    pub corner_radius: f32,
    /// Levels for the inner-roll region (default 1).
    pub roll_levels: u8,
    /// Levels at the corner (default 1); graded down to 1 at the corner radius.
    pub corner_levels: u8,
    /// How far in front of the lip line (along `forward`, model units) the
    /// roll region may reach (default 0.5 mm).
    pub roll_front: f32,
}

impl Default for MouthOptions {
    fn default() -> Self {
        MouthOptions {
            contact_eps: 0.004,
            geodesic_ratio: 3.0,
            geodesic_slack: 0.002,
            roll_radius: 0.10,
            corner_radius: 0.12,
            roll_levels: 1,
            corner_levels: 1,
            roll_front: 0.0005,
        }
    }
}

/// A detected mouth.
#[derive(Clone, Debug, PartialEq)]
pub struct Mouth {
    /// Lip contact vertices (every vertex at a contact position, seams included), sorted.
    pub contact: Vec<u32>,
    /// Lip corner vertices: `[left, right]` (character's left = `up x forward`).
    pub corners: [u32; 2],
    /// Corner positions.
    pub corner_pos: [[f32; 3]; 2],
    /// Distance between the corners.
    pub width: f32,
    /// Mean position of the contact vertices.
    pub center: [f32; 3],
    /// Positions of the contact vertices (carried by [`Mouth::snap_to`]).
    pub contact_pos: Vec<[f32; 3]>,
    /// Face forward axis (from the hint).
    pub forward: [f32; 3],
}

impl Mouth {
    /// The same landmarks on another mesh of the same head (a decimated
    /// tier): corners snap to the nearest vertex, contact vertices are the
    /// nearest vertex of each contact position. Positions, width, centre and
    /// axes are kept, so levels on the tier follow the full mesh's lip line.
    pub fn snap_to(&self, positions: &[[f32; 3]]) -> Mouth {
        let nearest = |q: [f32; 3]| -> u32 {
            let mut best = (f32::INFINITY, 0u32);
            for (i, &p) in positions.iter().enumerate() {
                let d = len(sub(p, q));
                if d < best.0 {
                    best = (d, i as u32);
                }
            }
            best.1
        };
        let mut contact: Vec<u32> = self.contact_pos.iter().map(|&q| nearest(q)).collect();
        contact.sort_unstable();
        contact.dedup();
        Mouth {
            contact,
            corners: [nearest(self.corner_pos[0]), nearest(self.corner_pos[1])],
            ..self.clone()
        }
    }
}

/// Why no mouth was found.
#[derive(Clone, Debug, PartialEq)]
pub enum MouthError {
    /// No vertex pair inside the hint ball looks like touching lips.
    NoContact,
    /// A triangle references a missing vertex.
    BadIndex,
}

impl fmt::Display for MouthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MouthError::NoContact => write!(f, "no lip contact found inside the hint ball"),
            MouthError::BadIndex => write!(f, "a triangle references a missing vertex"),
        }
    }
}
impl std::error::Error for MouthError {}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn len(a: [f32; 3]) -> f32 {
    dot(a, a).sqrt()
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Welded adjacency (CSR, neighbours sorted).
pub(crate) struct Adjacency {
    pub(crate) gw: Vec<u32>,
    pub(crate) wrep: Vec<u32>,
    off: Vec<u32>,
    nb: Vec<u32>,
}

impl Adjacency {
    pub(crate) fn new(positions: &[[f32; 3]], triangles: &[[u32; 3]]) -> Self {
        let (gw, wrep) = weld(positions);
        let nw = wrep.len();
        let mut e: Vec<(u32, u32)> = Vec::with_capacity(triangles.len() * 6);
        for t in triangles {
            for j in 0..3 {
                let (a, b) = (gw[t[j] as usize], gw[t[(j + 1) % 3] as usize]);
                if a != b {
                    e.push((a, b));
                    e.push((b, a));
                }
            }
        }
        e.sort_unstable();
        e.dedup();
        let mut off = vec![0u32; nw + 1];
        for &(a, _) in &e {
            off[a as usize + 1] += 1;
        }
        for i in 0..nw {
            off[i + 1] += off[i];
        }
        let nb = e.into_iter().map(|x| x.1).collect();
        Adjacency { gw, wrep, off, nb }
    }
    pub(crate) fn neighbours(&self, w: u32) -> &[u32] {
        &self.nb[self.off[w as usize] as usize..self.off[w as usize + 1] as usize]
    }
    /// Connected component per welded vertex (the smallest welded index in it).
    pub(crate) fn components(&self) -> Vec<u32> {
        let nw = self.wrep.len();
        let mut comp = vec![u32::MAX; nw];
        let mut stack = Vec::new();
        for s in 0..nw as u32 {
            if comp[s as usize] != u32::MAX {
                continue;
            }
            comp[s as usize] = s;
            stack.push(s);
            while let Some(v) = stack.pop() {
                for &u in self.neighbours(v) {
                    if comp[u as usize] == u32::MAX {
                        comp[u as usize] = s;
                        stack.push(u);
                    }
                }
            }
        }
        comp
    }
}

/// Vertices in the same connected component (welded by position) as
/// `seed`. Mouth parts that are separate pieces (teeth, gums, tongue, a
/// mouth bag) in the same primitive come out false.
pub fn same_component(positions: &[[f32; 3]], triangles: &[[u32; 3]], seed: u32) -> Vec<bool> {
    let adj = Adjacency::new(positions, triangles);
    let comp = adj.components();
    let c = comp[adj.gw[seed as usize] as usize];
    adj.gw.iter().map(|&w| comp[w as usize] == c).collect()
}

/// Finds the lip contact line and the lip corners (see the module docs).
pub fn detect_mouth(
    positions: &[[f32; 3]],
    triangles: &[[u32; 3]],
    hint: &MouthHint,
    opts: &MouthOptions,
) -> Result<Mouth, MouthError> {
    if triangles
        .iter()
        .any(|t| t.iter().any(|&i| i as usize >= positions.len()))
    {
        return Err(MouthError::BadIndex);
    }
    let adj = Adjacency::new(positions, triangles);
    let comp = adj.components();
    let wpos = |w: u32| positions[adj.wrep[w as usize] as usize];
    let nw = adj.wrep.len();
    let mut ball: Vec<u32> = (0..nw as u32)
        .filter(|&w| len(sub(wpos(w), hint.center)) < hint.radius)
        .collect();
    ball.sort_by(|&a, &b| wpos(a)[0].total_cmp(&wpos(b)[0]).then(a.cmp(&b)));
    let eps = opts.contact_eps;
    let mut is_contact = vec![false; nw];
    // Dijkstra scratch: distance per welded vertex (valid if stamp == a).
    let mut dist = vec![f32::INFINITY; nw];
    let mut stamp = vec![u32::MAX; nw];
    let mut heap: std::collections::BinaryHeap<(std::cmp::Reverse<u32>, u32)> =
        std::collections::BinaryHeap::new();
    for (ia, &a) in ball.iter().enumerate() {
        let pa = wpos(a);
        let partners: Vec<(u32, f32)> = ball[ia + 1..]
            .iter()
            .take_while(|&&b| wpos(b)[0] - pa[0] < eps)
            .map(|&b| (b, len(sub(wpos(b), pa))))
            // Lips only: both sides of a contact are one surface (a tooth
            // in front of a lip is a separate piece, not a contact).
            .filter(|&(b, d)| d < eps && comp[b as usize] == comp[a as usize])
            .collect();
        if partners.is_empty() {
            continue;
        }
        let cutoff = partners
            .iter()
            .map(|&(_, d)| opts.geodesic_ratio * d + opts.geodesic_slack)
            .fold(0f32, f32::max);
        // Dijkstra from a up to `cutoff` (keys are f32 bits: non-negative floats order as ints).
        heap.clear();
        dist[a as usize] = 0.0;
        stamp[a as usize] = a;
        heap.push((std::cmp::Reverse(0f32.to_bits()), a));
        while let Some((std::cmp::Reverse(kb), v)) = heap.pop() {
            let dv = f32::from_bits(kb);
            if dv > dist[v as usize] || dv > cutoff {
                continue;
            }
            let pv = wpos(v);
            for &u in adj.neighbours(v) {
                let du = dv + len(sub(wpos(u), pv));
                if stamp[u as usize] != a || du < dist[u as usize] {
                    stamp[u as usize] = a;
                    dist[u as usize] = du;
                    if du <= cutoff {
                        heap.push((std::cmp::Reverse(du.to_bits()), u));
                    }
                }
            }
        }
        for (b, d) in partners {
            let g = if stamp[b as usize] == a {
                dist[b as usize]
            } else {
                f32::INFINITY
            };
            if g > opts.geodesic_ratio * d + opts.geodesic_slack {
                is_contact[a as usize] = true;
                is_contact[b as usize] = true;
            }
        }
    }
    let cw: Vec<u32> = (0..nw as u32).filter(|&w| is_contact[w as usize]).collect();
    if cw.is_empty() {
        return Err(MouthError::NoContact);
    }
    let lat = cross(hint.up, hint.forward);
    let mut center = [0f32; 3];
    for &w in &cw {
        let p = wpos(w);
        for d in 0..3 {
            center[d] += p[d] / cw.len() as f32;
        }
    }
    let key = |w: u32| dot(sub(wpos(w), center), lat);
    let left = *cw
        .iter()
        .max_by(|&&a, &&b| key(a).total_cmp(&key(b)).then(b.cmp(&a)))
        .expect("non-empty");
    let right = *cw
        .iter()
        .min_by(|&&a, &&b| key(a).total_cmp(&key(b)).then(a.cmp(&b)))
        .expect("non-empty");
    let contact: Vec<u32> = (0..positions.len() as u32)
        .filter(|&g| is_contact[adj.gw[g as usize] as usize])
        .collect();
    let cl = wpos(left);
    let cr = wpos(right);
    Ok(Mouth {
        contact,
        corners: [adj.wrep[left as usize], adj.wrep[right as usize]],
        corner_pos: [cl, cr],
        width: len(sub(cl, cr)),
        center,
        contact_pos: cw.iter().map(|&w| wpos(w)).collect(),
        forward: hint.forward,
    })
}

/// Per-vertex refinement levels for a detected mouth (see the module
/// docs). `scale` grows the region from the corners: the corner disks have
/// radius `scale * corner_radius * width`, and the inner-roll band (within
/// `roll_radius * width` of the lip line, on or behind it) is taken only up
/// to `scale * 0.6 * width` from the nearer corner, so a small budget buys
/// the corners first and a larger one runs the roll in toward the middle.
pub fn mouth_levels(
    positions: &[[f32; 3]],
    mouth: &Mouth,
    opts: &MouthOptions,
    scale: f32,
) -> Vec<u8> {
    let rr = opts.roll_radius * mouth.width;
    // Corner-first, never the middle of the lip line: the corner disk stops
    // at a quarter of the width, the roll band at 0.3 of it from a corner.
    let rc = (scale * opts.corner_radius).min(0.25) * mouth.width;
    let reach = (scale * 0.6).min(0.3) * mouth.width;
    positions
        .iter()
        .map(|&p| {
            let dc = mouth
                .corner_pos
                .iter()
                .map(|&c| len(sub(p, c)))
                .fold(f32::INFINITY, f32::min);
            if dc > reach.max(rc) + rr {
                return 0;
            }
            let mut l = 0;
            if opts.corner_levels > 0 && dc < rc {
                // Graded: the full level at the corner, one less per
                // 1/corner_levels of the radius outwards.
                let k = opts.corner_levels as f32;
                l = (opts.corner_levels - ((dc / rc) * k) as u8).max(1);
            }
            if l < opts.roll_levels && dc < reach {
                let near = mouth
                    .contact_pos
                    .iter()
                    .map(|&c| (len(sub(p, c)), c))
                    .min_by(|a, b| a.0.total_cmp(&b.0));
                if let Some((d, c)) = near {
                    if d < rr && dot(sub(p, c), mouth.forward) < opts.roll_front {
                        l = opts.roll_levels;
                    }
                }
            }
            l
        })
        .collect()
}

/// Refines the mouth within a triangle budget: the largest region scale
/// (0..=2, deterministic) whose refinement adds at most
/// `max_added_triangles`, with no triangle made worse at rest
/// ([`rest_quality_bad`](super::rest_quality_bad)). Returns the refinement,
/// its levels and the scale.
pub fn refine_mouth(
    positions: &[[f32; 3]],
    triangles: &[[u32; 3]],
    mouth: &Mouth,
    opts: &MouthOptions,
    max_added_triangles: usize,
    ropts: &super::RefineOptions,
) -> Result<(super::Refined, Vec<u8>, f32), super::RefineError> {
    refine_mouth_gated(positions, triangles, mouth, opts, max_added_triangles, ropts, |r| {
        super::rest_quality_bad(positions, triangles, r)
    })
}

/// [`refine_mouth`] with a caller's acceptance test: `gate` returns the
/// original triangles it rejects (e.g. ones that newly flip under a morph;
/// empty = accept). Up to 16 repair rounds: fit the scale to the budget by
/// bisection, refine, and keep the rejected triangles whole
/// ([`refine_region_protected`](super::refine_region_protected)); a triangle
/// rejected a third time also takes its vertices (then wider rings) out of
/// the region. Then the scale steps down by 8%
/// (up to 12 times). Scale 0 (no refinement) if nothing passes.
/// Deterministic.
pub fn refine_mouth_gated(
    positions: &[[f32; 3]],
    triangles: &[[u32; 3]],
    mouth: &Mouth,
    opts: &MouthOptions,
    max_added_triangles: usize,
    ropts: &super::RefineOptions,
    gate: impl Fn(&super::Refined) -> Vec<u32>,
) -> Result<(super::Refined, Vec<u8>, f32), super::RefineError> {
    let n = positions.len();
    // Only the lips' own surface: separate pieces (teeth, gums, tongue, a
    // mouth bag) in the same primitive keep their vertices and triangles.
    let skin = same_component(positions, triangles, mouth.corners[0]);
    let protect = std::cell::RefCell::new(vec![false; triangles.len()]);
    let run = |s: f32, blocked: &[bool]| -> Result<(super::Refined, Vec<u8>), super::RefineError> {
        let mut lv = mouth_levels(positions, mouth, opts, s);
        for ((l, &b), &k) in lv.iter_mut().zip(blocked).zip(&skin) {
            if b || !k {
                *l = 0;
            }
        }
        let pr = protect.borrow();
        Ok((super::refine_region_protected(positions, triangles, &lv, &pr, ropts)?, lv))
    };
    let none = vec![false; n];
    // Largest scale within the budget with the current blocked set.
    let fit = |blocked: &[bool]| -> Result<f32, super::RefineError> {
        let (mut lo, mut hi) = (0f32, 2f32);
        if run(hi, blocked)?.0.added_triangles() <= max_added_triangles {
            return Ok(hi);
        }
        for _ in 0..12 {
            let mid = 0.5 * (lo + hi);
            if run(mid, blocked)?.0.added_triangles() <= max_added_triangles {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        Ok(lo)
    };
    // Vertex -> triangles, for 1-ring blocking.
    let mut vt: Vec<Vec<u32>> = vec![Vec::new(); n];
    for (f, t) in triangles.iter().enumerate() {
        for &v in t {
            vt[v as usize].push(f as u32);
        }
    }
    let mut blocked = vec![false; n];
    let mut hits = vec![0u8; triangles.len()];
    // Repair rounds: refit the budget to what is left, test, block the
    // rejected parts, repeat.
    for _ in 0..16 {
        let s = fit(&blocked)?;
        if s <= 0.0 {
            break;
        }
        let r = run(s, &blocked)?;
        let bad = gate(&r.0);
        if bad.is_empty() {
            return Ok((r.0, r.1, s));
        }
        for &f in &bad {
            let f = f as usize;
            hits[f] = hits[f].saturating_add(1);
            // First, keep the triangle whole (its edges unsplit); only if it
            // keeps coming back, take vertices out of the region too.
            protect.borrow_mut()[f] = true;
            if hits[f] < 3 {
                continue;
            }
            // Block the triangle's vertices, then one more ring per repeat
            // (closure can reach it from further out).
            let mut front: Vec<u32> = triangles[f].to_vec();
            for &v in &front {
                blocked[v as usize] = true;
            }
            // Rings: 0, 1, 2, 4, 6, ... (closure chains along slivers).
            let rings = 2 * (hits[f] - 3);
            for _ in 0..rings {
                let mut next = Vec::new();
                for &v in &front {
                    for &g in &vt[v as usize] {
                        for &w in &triangles[g as usize] {
                            if !blocked[w as usize] {
                                blocked[w as usize] = true;
                                next.push(w);
                            }
                        }
                    }
                }
                front.extend(next);
            }
        }
    }
    // Then shrink the scale with the blocked set kept.
    let mut s = fit(&blocked)?;
    for _ in 0..12 {
        if s <= 0.0 {
            break;
        }
        s *= 0.92;
        let r = run(s, &blocked)?;
        if gate(&r.0).is_empty() {
            return Ok((r.0, r.1, s));
        }
    }
    let r = run(0.0, &none)?;
    Ok((r.0, r.1, 0.0))
}

/// Settings for [`round_corners`].
#[derive(Clone, Copy, Debug)]
pub struct RoundCorners {
    /// Reach from each corner along the lip line, as a fraction of the
    /// mouth width (default 0.2). Nothing beyond it changes.
    pub radius: f32,
    /// Blend from the target's own V towards the round arc, 0..1
    /// (default 0.8).
    pub strength: f32,
    /// How far the corner moves outwards when fully open, as a fraction of
    /// the mouth width (default 0.02): corners go out, not in.
    pub out: f32,
    /// Lip separation (fraction of the width) that counts as fully open
    /// (default 0.05).
    pub open_at: f32,
    /// Horizontal reach of the round arc from the corner, as a fraction of
    /// the mouth width (default 0.12). Must be below `radius`.
    pub arc: f32,
    /// How far the lip-line change carries into the surrounding lip skin,
    /// as a fraction of the mouth width (default 0.05).
    pub spread: f32,
}

impl Default for RoundCorners {
    fn default() -> Self {
        RoundCorners { radius: 0.2, strength: 0.8, out: 0.02, open_at: 0.05, arc: 0.12, spread: 0.05 }
    }
}

/// Rounds the open-mouth corners of a jaw-open target.
///
/// In the target's open pose each lip edge leaves the corner as a straight
/// arm, so the opening is a pinched V. For each corner this reshapes the
/// opening into a quarter ellipse: an arm vertex at distance `x` inwards
/// of the corner (in the face plane) gets the vertical offset
/// `b * sqrt(1 - (1 - x/a)^2)` for `x < a`, where `a = arc * width` and `b`
/// is the arm's own offset at `x = a`, measured from the target (so the
/// arc meets the untouched lip line with the same height). The vertex
/// moves `strength * open` of the way there, `open` being how far the
/// target parts the lips at that corner (0 closed .. 1 at `open_at`). The
/// corner moves outwards by `out * width * open`, and the change carries
/// into the lip skin within `spread * width` of the lip line (nearest
/// changed vertex in the open pose, smooth falloff). Closed lips (no
/// parting) are left alone. Only the target's deltas change: rest
/// positions, vertex order, every other attribute and other targets are
/// untouched; nothing beyond `radius * width` from a corner moves.
/// `movable` (one flag per vertex, e.g. [`same_component`] of a corner)
/// keeps teeth, tongue and the mouth bag still when they share the mesh.
/// Apply it to the jaw-open target; expressions that mix in jaw open get
/// their share. Deterministic.
pub fn round_corners(
    positions: &[[f32; 3]],
    mouth: &Mouth,
    target: &mut super::SparseDeltas,
    rc: &RoundCorners,
    movable: Option<&[bool]>,
) {
    let ok = |v: usize| movable.is_none_or(|m| m.get(v).copied().unwrap_or(false));
    let n = positions.len();
    if rc.strength <= 0.0 && rc.out <= 0.0 {
        return;
    }
    let w = mouth.width;
    let lat = sub(mouth.corner_pos[0], mouth.corner_pos[1]);
    let up = {
        let u = cross(mouth.forward, lat);
        let l = len(u).max(1e-12);
        [u[0] / l, u[1] / l, u[2] / l]
    };
    let near_line = |p: [f32; 3]| mouth.contact_pos.iter().any(|&c| len(sub(p, c)) < 0.08 * w);
    let mut dense = target.to_dense(n);
    let orig = dense.clone();
    let mut changed = false;
    let a = rc.arc.min(rc.radius * 0.95) * w;
    for (ci, &cp) in mouth.corner_pos.iter().enumerate() {
        let c0 = mouth.corners[ci] as usize;
        if c0 >= n {
            continue;
        }
        let cpos = positions[c0];
        let mut inw = sub(mouth.corner_pos[1 - ci], cp);
        let d = dot(inw, up);
        inw = [inw[0] - d * up[0], inw[1] - d * up[1], inw[2] - d * up[2]];
        let l = len(inw).max(1e-12);
        inw = [inw[0] / l, inw[1] / l, inw[2] / l];
        let cd = orig[c0];
        let c_def = add(cpos, cd);
        // Arms: lip-line vertices inward of the corner within reach.
        let arms: Vec<usize> = (0..n)
            .filter(|&v| {
                let r0 = sub(positions[v], cpos);
                ok(v) && len(r0) < rc.radius * w && len(r0) > 0.0 && dot(r0, inw) > 0.0 && near_line(positions[v])
            })
            .collect();
        // Which lip: the side the target moves it to, relative to the corner.
        let side = |v: usize| if dot(sub(orig[v], cd), up) >= 0.0 { 1.0f32 } else { -1.0 };
        // How open the corner is: mean parting of the arms beyond rest.
        let mut part = 0f32;
        for &v in &arms {
            let y = dot(sub(add(positions[v], orig[v]), c_def), up).abs();
            let y0 = dot(sub(positions[v], cpos), up).abs();
            part += (y - y0).max(0.0);
        }
        let open = if arms.is_empty() { 0.0 } else { (part / arms.len() as f32 / (rc.open_at * w)).clamp(0.0, 1.0) };
        if open <= 0.0 {
            continue;
        }
        let shift = scale3(inw, -rc.out * w * open);
        let c_new = add(c_def, shift);
        // Arc height per lip: the arms' mean offset around x = a.
        let mut bsum = [0f32; 2];
        let mut bcnt = [0f32; 2];
        for &v in &arms {
            let r = sub(add(positions[v], orig[v]), c_new);
            let x = dot(r, inw);
            if x > 0.8 * a && x < 1.25 * a {
                let k = if side(v) > 0.0 { 0 } else { 1 };
                bsum[k] += dot(r, up).abs();
                bcnt[k] += 1.0;
            }
        }
        // Lip-line displacement (deformed space) per changed vertex.
        let mut moved: Vec<(usize, [f32; 3])> = Vec::new();
        for v in 0..n {
            if positions[v] == cpos && ok(v) {
                moved.push((v, shift));
            }
        }
        for &v in &arms {
            let p = add(positions[v], orig[v]);
            let r = sub(p, c_new);
            let x = dot(r, inw);
            let k = if side(v) > 0.0 { 0 } else { 1 };
            if x <= 0.0 || x >= a || bcnt[k] == 0.0 {
                // Outside the arc: the corner shift fades out over the reach.
                let t = (len(sub(positions[v], cpos)) / (rc.radius * w)).clamp(0.0, 1.0);
                let f = (1.0 - t) * (1.0 - t);
                moved.push((v, scale3(shift, f)));
                continue;
            }
            let b = bsum[k] / bcnt[k];
            let u = 1.0 - x / a;
            let yt = side(v) * b * (1.0 - u * u).max(0.0).sqrt();
            let y = dot(r, up);
            let dy = rc.strength * open * (yt - y);
            let t = (len(sub(positions[v], cpos)) / (rc.radius * w)).clamp(0.0, 1.0);
            let f = (1.0 - t) * (1.0 - t);
            moved.push((v, add(scale3(up, dy), scale3(shift, f))));
        }
        let mut is_moved = vec![false; n];
        for &(v, _) in &moved {
            is_moved[v] = true;
        }
        for &(v, dv) in &moved {
            dense[v] = add(orig[v], dv);
            changed = true;
        }
        // Carry into the lip skin: nearest changed vertex in the open pose.
        let sp = rc.spread * w;
        if sp > 0.0 && !moved.is_empty() {
            let dpos: Vec<([f32; 3], [f32; 3])> =
                moved.iter().map(|&(v, dv)| (add(positions[v], orig[v]), dv)).collect();
            for v in 0..n {
                if !ok(v) || is_moved[v] || len(sub(positions[v], cpos)) >= rc.radius * w {
                    continue;
                }
                let p = add(positions[v], orig[v]);
                let mut best = (f32::INFINITY, [0f32; 3]);
                for &(q, dv) in &dpos {
                    let dd = len(sub(p, q));
                    if dd < best.0 {
                        best = (dd, dv);
                    }
                }
                if best.0 < sp {
                    let t = best.0 / sp;
                    let f = 1.0 - t * t * (3.0 - 2.0 * t);
                    if f > 0.0 {
                        dense[v] = add(orig[v], scale3(best.1, f));
                        changed = true;
                    }
                }
            }
        }
    }
    if changed {
        *target = super::SparseDeltas::from_dense(&dense);
    }
}

fn scale3(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flattened torus-like "mouth": two thin lips (upper and lower strips
    /// of a closed tube) touching along y = 0.
    fn lips() -> (Vec<[f32; 3]>, Vec<[u32; 3]>) {
        // A tube around the x axis, squashed flat so its top and bottom
        // walls nearly touch (open at the ends).
        let nu = 24usize; // around
        let nx = 21usize; // along x
        let mut p = Vec::new();
        for i in 0..nx {
            let x = -0.025 + 0.05 * i as f32 / (nx - 1) as f32;
            for j in 0..nu {
                let a = std::f32::consts::TAU * j as f32 / nu as f32;
                // Squashed flat: the top and bottom walls are 1 mm apart.
                let y = if j < nu / 2 { 0.0005 } else { -0.0005 };
                p.push([x, y, 0.01 * a.cos()]);
            }
        }
        let mut f = Vec::new();
        for i in 0..nx - 1 {
            for j in 0..nu {
                let a = (i * nu + j) as u32;
                let b = (i * nu + (j + 1) % nu) as u32;
                let c = ((i + 1) * nu + j) as u32;
                let d = ((i + 1) * nu + (j + 1) % nu) as u32;
                f.push([a, c, b]);
                f.push([b, c, d]);
            }
        }
        (p, f)
    }

    #[test]
    fn finds_contact_and_corners() {
        let (p, f) = lips();
        let hint = MouthHint {
            center: [0.0, 0.0, 0.0],
            radius: 0.05,
            up: [0.0, 1.0, 0.0],
            forward: [0.0, 0.0, 1.0],
        };
        let opts = MouthOptions {
            contact_eps: 0.0015,
            ..MouthOptions::default()
        };
        let m = detect_mouth(&p, &f, &hint, &opts).unwrap();
        assert!(!m.contact.is_empty());
        assert!(m.corner_pos[0][0] > 0.0 && m.corner_pos[1][0] < 0.0);
        let lv = mouth_levels(&p, &m, &opts, 1.0);
        assert!(lv.contains(&1));
        let (r, _, _) =
            refine_mouth(&p, &f, &m, &opts, 60, &super::super::RefineOptions::default()).unwrap();
        assert!(r.added_triangles() <= 60);
    }

    /// Jaw-open-like target on the flat lips: each lip wall moves away from
    /// the other in proportion to its distance from the nearer corner (a V).
    fn v_open(p: &[[f32; 3]]) -> super::super::SparseDeltas {
        let d: Vec<[f32; 3]> = p
            .iter()
            .map(|q| {
                let k = 0.2 * (0.025 - q[0].abs()).max(0.0);
                [0.0, if q[1] > 0.0 { k } else { -k }, 0.0]
            })
            .collect();
        super::super::SparseDeltas::from_dense(&d)
    }

    fn lips_mouth(p: &[[f32; 3]], f: &[[u32; 3]]) -> Mouth {
        let hint = MouthHint { center: [0.0; 3], radius: 0.05, up: [0.0, 1.0, 0.0], forward: [0.0, 0.0, 1.0] };
        let opts = MouthOptions { contact_eps: 0.0015, ..MouthOptions::default() };
        detect_mouth(p, f, &hint, &opts).unwrap()
    }

    #[test]
    fn round_corners_rounds_open_and_keeps_closed() {
        let (p, f) = lips();
        let m = lips_mouth(&p, &f);
        let rc = RoundCorners::default();
        // Closed lips: nothing changes.
        let mut closed = super::super::SparseDeltas::from_dense(&vec![[0.0; 3]; p.len()]);
        let before = closed.clone();
        round_corners(&p, &m, &mut closed, &rc, None);
        assert_eq!(closed.to_dense(p.len()), before.to_dense(p.len()));
        // Nothing movable: nothing changes.
        let mut t = v_open(&p);
        let orig = t.to_dense(p.len());
        round_corners(&p, &m, &mut t, &rc, Some(&vec![false; p.len()]));
        assert_eq!(t.to_dense(p.len()), orig);
        // Open: changes stay within the reach, and the lips part more next
        // to the corners (the V turns into a rounded opening).
        let mut t = v_open(&p);
        round_corners(&p, &m, &mut t, &rc, None);
        let after = t.to_dense(p.len());
        let mut grew = 0;
        for i in 0..p.len() {
            if after[i] != orig[i] {
                let dc = m.corner_pos.iter().map(|&c| len(sub(p[i], c))).fold(f32::INFINITY, f32::min);
                assert!(dc < rc.radius * m.width + 1e-6, "vertex {i} moved {dc} from a corner");
                if after[i][1].abs() > orig[i][1].abs() + 1e-6 {
                    grew += 1;
                }
            }
        }
        assert!(grew > 0, "no lip vertex opened further");
        // Deterministic.
        let mut t2 = v_open(&p);
        round_corners(&p, &m, &mut t2, &rc, None);
        assert_eq!(t2.to_dense(p.len()), after);
    }
}
