//! Edge bevel planning.
//!
//! At every vertex with bevelled edges, walk its edges in rotation order.
//! Each face corner ("sector") between two edges gets new **nodes**:
//!
//! * both edges bevelled: the point where their offset lines meet inside
//!   the face;
//! * one bevelled: the point where the other (kept) edge crosses the
//!   bevelled edge's offset line, i.e. a split of the kept edge. A kept edge
//!   between two bevelled ones gets one split, at the mean of the two
//!   distances;
//! * neither: nothing; the corner keeps the vertex unless both edges were
//!   split.
//!
//! The original vertex survives only when some kept edge still ends at it.
//! Each bevelled edge becomes a strip of `segments` quads between its
//! profiles at the two ends; the hole left at each vertex is filled by a
//! vertex patch (see `patch.rs`), except where exactly two bevelled edges
//! pass through (their strips share one profile) and at a terminal end of
//! valence 3 (the profile becomes part of the remaining face).
//!
//! All node offsets are linear in the bevel width, so clamping computes them
//! once at full width, finds the largest scale `c <= 1` at which no two
//! nodes on one edge pass each other, and places them at `c`. The scale is
//! found per **cluster**: the bevelled vertices joined by bevelled edges and
//! by edges that carry nodes from both ends (the only nodes that can pass
//! each other). Separate clusters do not interact, so a tight spot (say the
//! tiny facets of a drilled hole's rim) shrinks only its own cluster, not a
//! long edge elsewhere on the part. A bevelled edge's two ends are always
//! in one cluster, so each strip keeps one width.
//!
//! Limitation (as before clusters): only nodes on a shared edge are
//! compared. Offset lines that cross inside one face without a node on a
//! common edge (an hourglass-shaped n-gon whose waist is narrower than two
//! widths, bevelled on both sides) are not detected; the flipped-face
//! fallback in `mod.rs` catches only the cases that turn a face over.

use super::assemble::Out;
use super::patch::{self, Patch};
use super::profile::ProfileTable;
use crate::math::{add, cross, dot, length, normalize, scale, sub, Point3, Vec3};
use crate::mesh::{Mesh, NONE};

/// How far along an edge clamped nodes may go (fraction of the edge length
/// shared by the nodes at its two ends).
pub(super) const CLAMP_MARGIN: f32 = 0.99;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    PassThrough,
    TerminalFace,
    TerminalGap,
    Patch,
}

struct VPlan {
    v: u32,
    hs: Vec<u32>,
    bev: Vec<bool>,
    /// Slide distance per rotation edge at full width (< 0: none).
    edge_t: Vec<f32>,
    /// Intersection offset per sector at full width, as `(a, b)` along
    /// the sector's in- and out-edge directions.
    sector_ab: Vec<Option<(f32, f32)>>,
    /// Offset-meet point (full width) of a run of 2+ kept edges between two
    /// bevelled edges, stored on every sector of the run.
    meet: Vec<Option<Vec3>>,
    meet_node: Vec<u32>,
    edge_node: Vec<u32>,
    sector_node: Vec<u32>,
    chains: Vec<Vec<u32>>,
    keep: bool,
    kind: Kind,
    /// Profile per bevelled rotation edge: vertex ids from the side of
    /// `face(hs[k])` to the side of `face(twin hs[k])`, and the centre.
    prof: Vec<Option<(Vec<u32>, Point3)>>,
    bidx: Vec<usize>,
    comb: Vec<Vec<u32>>,
}

pub(super) struct EdgeBevel<'a> {
    pub(super) bev: &'a [bool],
    pub(super) d: &'a [f32],
    pub(super) table: &'a ProfileTable,
    pub(super) clamp: bool,
}

pub(super) struct EdgePlanOut {
    /// Smallest cluster scale (1 = nothing clamped).
    pub(super) clamp_factor: f32,
    /// Bevelled edges in clusters scaled below 1.
    pub(super) clamped_edges: usize,
    /// Whether clamped clusters got different scales.
    pub(super) clamp_varies: bool,
}

fn find(parent: &mut [u32], mut i: u32) -> u32 {
    while parent[i as usize] != i {
        let g = parent[parent[i as usize] as usize];
        parent[i as usize] = g;
        i = g;
    }
    i
}

fn unit(m: &Mesh, v: u32, h: u32) -> (Vec3, f32) {
    let w = m.he[(h ^ 1) as usize].from;
    let e = sub(m.pos[w as usize], m.pos[v as usize]);
    let l = length(e);
    (if l > 0.0 { scale(e, 1.0 / l) } else { [0.0; 3] }, l)
}

pub(super) fn plan(out: &mut Out<'_>, p: &EdgeBevel<'_>) -> EdgePlanOut {
    let m = out.m;
    let nv = m.vertex_slots();
    let nf = m.face_slots();
    let seg = p.table.segments();
    let fnorm = m.face_normals();
    let mut nbev = vec![0u32; nv];
    for e in 0..m.halfedge_slots() / 2 {
        if p.bev[e] {
            nbev[m.he[2 * e].from as usize] += 1;
            nbev[m.he[2 * e + 1].from as usize] += 1;
        }
    }
    let mut vplan_of = vec![NONE; nv];
    let mut plans: Vec<VPlan> = Vec::new();
    // Phase 1: node offsets at full width.
    for v in 0..nv as u32 {
        if nbev[v as usize] == 0 {
            continue;
        }
        let hs: Vec<u32> = m.vertex_outgoing(crate::VertId(v)).map(|h| h.0).collect();
        let k_n = hs.len();
        let bev: Vec<bool> = hs.iter().map(|&h| p.bev[(h >> 1) as usize]).collect();
        let dirs: Vec<(Vec3, f32)> = hs.iter().map(|&h| unit(m, v, h)).collect();
        let mut tsum = vec![0.0f32; k_n];
        let mut tcnt = vec![0u32; k_n];
        let mut sector_ab = vec![None; k_n];
        for k in 0..k_n {
            let k1 = (k + 1) % k_n;
            let f = m.he[hs[k1] as usize].face;
            if f == NONE {
                continue;
            }
            let n = fnorm[f as usize];
            let (u_in, u_out) = (dirs[k].0, dirs[k1].0);
            let w_out = normalize(cross(n, u_out));
            let w_in = normalize(cross(u_in, n));
            let d_in = p.d[(hs[k] >> 1) as usize];
            let d_out = p.d[(hs[k1] >> 1) as usize];
            match (bev[k], bev[k1]) {
                (true, true) => {
                    let (da, db) = (dot(u_in, w_out), dot(u_out, w_in));
                    let ab = if da.abs() < 0.02 || db.abs() < 0.02 {
                        // Nearly straight corner: step off perpendicular.
                        let off = scale(add(scale(w_in, d_in), scale(w_out, d_out)), 0.5);
                        (dot(off, u_in).max(0.0), dot(off, u_out).max(0.0))
                    } else {
                        (d_out / da, d_in / db)
                    };
                    sector_ab[k] = Some(ab);
                }
                (true, false) => {
                    tsum[k1] += d_in / dot(u_out, w_in).max(0.05);
                    tcnt[k1] += 1;
                }
                (false, true) => {
                    tsum[k] += d_out / dot(u_in, w_out).max(0.05);
                    tcnt[k] += 1;
                }
                (false, false) => {}
            }
        }
        let mut edge_t: Vec<f32> = (0..k_n)
            .map(|k| {
                if bev[k] || tcnt[k] == 0 {
                    -1.0
                } else {
                    tsum[k] / tcnt[k] as f32
                }
            })
            .collect();
        // Runs of two or more kept edges between bevelled edges: the two
        // offset lines (each in the face on the run side of its edge) meet
        // in one point that replaces the vertex for the whole run.
        let mut meet: Vec<Option<Vec3>> = vec![None; k_n];
        let mut no_meet: Vec<(usize, usize, Vec3)> = Vec::new();
        let bl: Vec<usize> = (0..k_n).filter(|&k| bev[k]).collect();
        if bl.len() >= 2 {
            for i in 0..bl.len() {
                let (b0, b1) = (bl[i], bl[(i + 1) % bl.len()]);
                let kept = (b1 + k_n - b0 - 1) % k_n;
                if kept < 2 {
                    continue;
                }
                let f0 = m.he[hs[(b0 + 1) % k_n] as usize].face;
                let f1 = m.he[hs[b1] as usize].face;
                if f0 == NONE || f1 == NONE {
                    continue;
                }
                let (u0, u1) = (dirs[b0].0, dirs[b1].0);
                let w0 = normalize(cross(u0, fnorm[f0 as usize]));
                let w1 = normalize(cross(fnorm[f1 as usize], u1));
                let (d0, d1) = (p.d[(hs[b0] >> 1) as usize], p.d[(hs[b1] >> 1) as usize]);
                let (p0, p1) = (scale(w0, d0), scale(w1, d1));
                // Closest points of the lines p0 + s u0 and p1 + t u1.
                let b = dot(u0, u1);
                let den = 1.0 - b * b;
                let y = if den < 0.05 {
                    None
                } else {
                    let r = sub(p0, p1);
                    let (dd, ee) = (dot(u0, r), dot(u1, r));
                    let s_ = (b * ee - dd) / den;
                    let t_ = (ee - b * dd) / den;
                    let y = scale(add(add(p0, scale(u0, s_)), add(p1, scale(u1, t_))), 0.5);
                    (length(y) <= 4.0 * d0.max(d1) && y.iter().all(|c| c.is_finite())).then_some(y)
                };
                let Some(y) = y else {
                    // No usable meeting point (nearly parallel bevelled
                    // edges, e.g. at a steep cone apex, or nearly
                    // anti-parallel ones, e.g. a meridian loop through the
                    // flat pole of a fine UV sphere). A run of 3+ kept
                    // edges then keeps the vertex in its chain; see below.
                    // Both directions need it: limiting this to b > 0 left
                    // a hole at the pole of uv_sphere(1, 16, 64).
                    if kept >= 3 {
                        no_meet.push((b0, b1, scale(add(p0, p1), 0.5)));
                    }
                    continue;
                };
                let mut s = b0;
                while s != b1 {
                    meet[s] = Some(y);
                    s = (s + 1) % k_n;
                    if s != b1 {
                        edge_t[s] = -1.0;
                    }
                }
            }
            // Two or more such runs would each keep the vertex in their
            // chain, and the corner patch would pinch at it (an open hole):
            // give each of them one node between the two offset points.
            if no_meet.len() >= 2 {
                for &(b0, b1, y) in &no_meet {
                    let mut s = b0;
                    while s != b1 {
                        meet[s] = Some(y);
                        s = (s + 1) % k_n;
                        if s != b1 {
                            edge_t[s] = -1.0;
                        }
                    }
                }
            }
        }
        vplan_of[v as usize] = plans.len() as u32;
        plans.push(VPlan {
            v,
            hs,
            bev,
            edge_t,
            sector_ab,
            meet,
            meet_node: vec![NONE; k_n],
            edge_node: vec![NONE; k_n],
            sector_node: vec![NONE; k_n],
            chains: vec![Vec::new(); k_n],
            keep: false,
            kind: Kind::Patch,
            prof: vec![None; k_n],
            bidx: Vec::new(),
            comb: Vec::new(),
        });
    }
    // Phase 2: clamp, per cluster (see the module docs). `cs[i]` is the
    // scale of plan `i`.
    let mut cs = vec![1.0f32; plans.len()];
    let mut clamped_edges = 0usize;
    if p.clamp {
        let ne = m.halfedge_slots() / 2;
        let mut along = vec![[0.0f32; 2]; ne];
        for vp in &plans {
            let k_n = vp.hs.len();
            let dir = |k: usize| unit(m, vp.v, vp.hs[k]).0;
            let delta = |s: usize| -> Option<Vec3> {
                // Offset of the node of sector `s` nearest... (intersection or slide)
                vp.meet[s].or(vp.sector_ab[s]
                    .map(|(a, b)| add(scale(dir(s), a), scale(dir((s + 1) % k_n), b))))
            };
            for k in 0..k_n {
                let h = vp.hs[k];
                let (e, end) = ((h >> 1) as usize, (h & 1) as usize);
                if vp.bev[k] {
                    let uk = dir(k);
                    let km = (k + k_n - 1) % k_n;
                    let mut a: f32 = 0.0;
                    // F1 side: sector before (km), F2 side: sector k.
                    for (s, other) in [(km, km), (k, (k + 1) % k_n)] {
                        let dlt = match delta(s) {
                            Some(d) => Some(d),
                            None if vp.edge_t[other] >= 0.0 => {
                                Some(scale(dir(other), vp.edge_t[other]))
                            }
                            None => None,
                        };
                        if let Some(d) = dlt {
                            a = a.max(dot(d, uk));
                        }
                    }
                    along[e][end] = a;
                } else if vp.edge_t[k] >= 0.0 {
                    along[e][end] = vp.edge_t[k];
                }
            }
        }
        let ends = |e: usize| {
            [
                vplan_of[m.he[2 * e].from as usize],
                vplan_of[m.he[2 * e + 1].from as usize],
            ]
        };
        let mut parent: Vec<u32> = (0..plans.len() as u32).collect();
        for (e, a) in along.iter().enumerate() {
            let [p0, p1] = ends(e);
            if p0 != NONE && p1 != NONE && (p.bev[e] || (a[0] > 0.0 && a[1] > 0.0)) {
                let (r0, r1) = (find(&mut parent, p0), find(&mut parent, p1));
                parent[r0.max(r1) as usize] = r0.min(r1);
            }
        }
        let mut cc = vec![1.0f32; plans.len()];
        for (e, a) in along.iter().enumerate() {
            let s = a[0] + a[1];
            if s > 1e-12 {
                let l = length(sub(
                    m.pos[m.he[2 * e].from as usize],
                    m.pos[m.he[2 * e + 1].from as usize],
                ));
                // Nodes sit only at ends with a plan; both ends of an edge
                // with nodes at both are in one cluster.
                let [p0, p1] = ends(e);
                let r = find(&mut parent, if a[0] > 0.0 && p0 != NONE { p0 } else { p1 });
                cc[r as usize] = cc[r as usize].min(CLAMP_MARGIN * l / s);
            }
        }
        for (i, c) in cs.iter_mut().enumerate() {
            *c = cc[find(&mut parent, i as u32) as usize];
        }
        clamped_edges = (0..m.halfedge_slots() / 2)
            .filter(|&e| p.bev[e] && cs[vplan_of[m.he[2 * e].from as usize] as usize] < 1.0)
            .count();
    }
    // Phase 3: nodes.
    for (vp, &c) in plans.iter_mut().zip(&cs) {
        let v = vp.v;
        let pv = m.pos[v as usize];
        let k_n = vp.hs.len();
        let dirs: Vec<(Vec3, f32)> = vp.hs.iter().map(|&h| unit(m, v, h)).collect();
        let to = |k: usize| m.he[(vp.hs[k] ^ 1) as usize].from;
        for k in 0..k_n {
            if vp.edge_t[k] >= 0.0 {
                let t = c * vp.edge_t[k];
                let f = if dirs[k].1 > 0.0 {
                    (t / dirs[k].1).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let pos = add(pv, scale(dirs[k].0, t));
                vp.edge_node[k] = out.add_vertex(pos, &[(v, 1.0 - f), (to(k), f)]);
            }
        }
        for k in 0..k_n {
            if let Some((a, b)) = vp.sector_ab[k] {
                let k1 = (k + 1) % k_n;
                let (a, b) = (c * a, c * b);
                let pos = add(pv, add(scale(dirs[k].0, a), scale(dirs[k1].0, b)));
                let fa = if dirs[k].1 > 0.0 { a / dirs[k].1 } else { 0.0 };
                let fb = if dirs[k1].1 > 0.0 {
                    b / dirs[k1].1
                } else {
                    0.0
                };
                vp.sector_node[k] =
                    out.add_vertex(pos, &[(v, 1.0 - fa - fb), (to(k), fa), (to(k1), fb)]);
            }
        }
        for k in 0..k_n {
            let Some(y) = vp.meet[k] else { continue };
            if vp.meet_node[k] != NONE {
                continue;
            }
            let y = scale(y, c);
            // Recipe: least squares of y in the two bevelled edge directions.
            let (mut b0, mut b1) = (k, k);
            while !vp.bev[b0] {
                b0 = (b0 + k_n - 1) % k_n;
            }
            while !vp.bev[(b1 + 1) % k_n] {
                b1 = (b1 + 1) % k_n;
            }
            let b1 = (b1 + 1) % k_n;
            let (u0, u1) = (dirs[b0].0, dirs[b1].0);
            let g = dot(u0, u1);
            let det = (1.0 - g * g).max(1e-6);
            let (r0, r1) = (dot(y, u0), dot(y, u1));
            let (al, be) = ((r0 - g * r1) / det, (r1 - g * r0) / det);
            let fa = if dirs[b0].1 > 0.0 {
                al / dirs[b0].1
            } else {
                0.0
            };
            let fb = if dirs[b1].1 > 0.0 {
                be / dirs[b1].1
            } else {
                0.0
            };
            let id = out.add_vertex(
                add(pv, y),
                &[
                    (v, 1.0 - fa.abs() - fb.abs()),
                    (to(b0), fa.abs()),
                    (to(b1), fb.abs()),
                ],
            );
            let mut s = b0;
            while s != b1 {
                vp.meet_node[s] = id;
                s = (s + 1) % k_n;
            }
        }
        vp.keep = (0..k_n).any(|k| {
            !vp.bev[k]
                && vp.edge_node[k] == NONE
                && vp.meet_node[k] == NONE
                && vp.meet_node[(k + k_n - 1) % k_n] == NONE
        });
        for k in 0..k_n {
            let k1 = (k + 1) % k_n;
            vp.chains[k] = if vp.meet_node[k] != NONE {
                vec![vp.meet_node[k]]
            } else if vp.sector_node[k] != NONE {
                vec![vp.sector_node[k]]
            } else if vp.bev[k] {
                vec![vp.edge_node[k1]]
            } else if vp.bev[k1] {
                vec![vp.edge_node[k]]
            } else {
                let (a, b) = (vp.edge_node[k], vp.edge_node[k1]);
                let mut ch = Vec::with_capacity(3);
                if a != NONE {
                    ch.push(a);
                }
                if a == NONE || b == NONE {
                    ch.push(v);
                }
                if b != NONE {
                    ch.push(b);
                }
                ch
            };
        }
        out.removed[v as usize] = !vp.keep;
        // Classification.
        vp.bidx = (0..k_n).filter(|&k| vp.bev[k]).collect();
        let nb = vp.bidx.len();
        vp.comb = (0..nb)
            .map(|i| {
                let (b0, b1) = (vp.bidx[i], vp.bidx[(i + 1) % nb]);
                let mut s = b0;
                let mut ch: Vec<u32> = Vec::new();
                loop {
                    for &x in &vp.chains[s] {
                        if ch.last() != Some(&x) {
                            ch.push(x);
                        }
                    }
                    s = (s + 1) % k_n;
                    if s == b1 {
                        break;
                    }
                }
                ch
            })
            .collect();
        vp.kind = if nb == 2 && vp.comb[0].len() == 1 && vp.comb[1].len() == 1 {
            Kind::PassThrough
        } else if nb == 1 && k_n == 3 {
            let mid = (vp.bidx[0] + 1) % k_n;
            if m.he[vp.hs[(mid + 1) % k_n] as usize].face == NONE {
                Kind::TerminalGap
            } else {
                Kind::TerminalFace
            }
        } else {
            Kind::Patch
        };
    }
    // Phase 4: profiles.
    for (vp, &c) in plans.iter_mut().zip(&cs) {
        let k_n = vp.hs.len();
        let pv = m.pos[vp.v as usize];
        let ctrl_is_v = matches!(
            vp.kind,
            Kind::PassThrough | Kind::TerminalFace | Kind::TerminalGap
        ) || vp.bidx.len() == 1;
        let bidx = vp.bidx.clone();
        let todo: &[usize] = if vp.kind == Kind::PassThrough {
            &bidx[..1]
        } else {
            &bidx[..]
        };
        for &k in todo {
            let lnode = *vp.chains[(k + k_n - 1) % k_n].last().expect("chain");
            let rnode = vp.chains[k][0];
            let (l, r) = (out.pos[lnode as usize], out.pos[rnode as usize]);
            let ctrl = if vp.bidx.len() == 1 && vp.keep {
                // Terminal end whose vertex stays (valence >= 4): round the
                // strip's end towards the edge, so the fan around the vertex
                // has area even on a flat surface.
                let (u, _) = unit(m, vp.v, vp.hs[k]);
                add(pv, scale(u, p.d[(vp.hs[k] >> 1) as usize] * c))
            } else if ctrl_is_v {
                pv
            } else {
                let (u, _) = unit(m, vp.v, vp.hs[k]);
                let pl = add(pv, scale(u, dot(sub(l, pv), u)));
                let pr = add(pv, scale(u, dot(sub(r, pv), u)));
                scale(add(pl, pr), 0.5)
            };
            let o = sub(add(l, r), ctrl);
            let ids = profile_points(out, p.table, lnode, rnode, o);
            vp.prof[k] = Some((ids, o));
        }
        if vp.kind == Kind::PassThrough {
            let (ids, o) = vp.prof[bidx[0]].clone().expect("set above");
            let mut rev = ids;
            rev.reverse();
            vp.prof[bidx[1]] = Some((rev, o));
        }
    }
    let plan_at = |v: u32| &plans[vplan_of[v as usize] as usize];
    // Phase 5: original faces.
    for f in 0..nf {
        if m.f_he[f] == crate::mesh::DEAD {
            continue;
        }
        let mut verts: Vec<u32> = Vec::new();
        let mut frames: Vec<u32> = Vec::new();
        for h in m.face_halfedges(crate::FaceId(f as u32)) {
            let h = h.0;
            let v = m.he[h as usize].from;
            if vplan_of[v as usize] == NONE {
                verts.push(v);
                frames.push(h);
                continue;
            }
            let vp = plan_at(v);
            let k_n = vp.hs.len();
            let kp = vp.hs.iter().position(|&x| x == h).expect("h leaves v");
            let s = (kp + k_n - 1) % k_n;
            let chain = &vp.chains[s];
            if vp.kind == Kind::TerminalFace && s == (vp.bidx[0] + 1) % k_n {
                let (pr, _) = vp.prof[vp.bidx[0]].as_ref().expect("profile");
                verts.push(chain[0]);
                for &x in pr[1..seg].iter().rev() {
                    verts.push(x);
                }
                verts.push(chain[chain.len() - 1]);
                frames.extend(std::iter::repeat_n(h, seg + 1));
            } else {
                verts.extend_from_slice(chain);
                frames.extend(std::iter::repeat_n(h, chain.len()));
            }
        }
        out.push_face(&verts, &frames, f as u32);
    }
    // Phase 6: strips.
    for e in 0..m.halfedge_slots() / 2 {
        if !p.bev[e] {
            continue;
        }
        let h = 2 * e as u32;
        let t = h ^ 1;
        let (v, w) = (m.he[h as usize].from, m.he[t as usize].from);
        let (vpv, vpw) = (plan_at(v), plan_at(w));
        let kv = vpv.hs.iter().position(|&x| x == h).expect("h leaves v");
        let kw = vpw.hs.iter().position(|&x| x == t).expect("t leaves w");
        let pv = &vpv.prof[kv].as_ref().expect("profile").0;
        let mut pw = vpw.prof[kw].as_ref().expect("profile").0.clone();
        pw.reverse();
        let (nh, nt) = (m.he[h as usize].next, m.he[t as usize].next);
        for r in 0..seg {
            let side1 = 2 * r < seg;
            let (fv, fw) = if side1 { (h, nh) } else { (nt, t) };
            let q = [pw[r], pv[r], pv[r + 1], pw[r + 1]];
            out.push_face(&q, &[fw, fv, fv, fw], m.he[fv as usize].face);
        }
    }
    // Phase 7: vertex patches.
    let convex = |e: usize| -> bool {
        let (f1, f2) = (m.he[2 * e].face, m.he[2 * e + 1].face);
        let c1 = m.face_centroid(crate::FaceId(f1));
        let c2 = m.face_centroid(crate::FaceId(f2));
        dot(fnorm[f1 as usize], sub(c2, c1)) <= 0.0
    };
    for vp in &plans {
        if vp.kind != Kind::Patch {
            continue;
        }
        let k_n = vp.hs.len();
        let nb = vp.bidx.len();
        let mut pt = Patch {
            sides: Vec::with_capacity(nb),
            chains: Vec::with_capacity(nb),
            apex: m.pos[vp.v as usize],
            cap: false,
            corner_frame: vec![0; nb],
            e: p.table.e,
        };
        let cv: Vec<bool> = vp
            .bidx
            .iter()
            .map(|&k| convex((vp.hs[k] >> 1) as usize))
            .collect();
        if cv.iter().any(|&x| x != cv[0]) {
            pt.e = 1.0;
        }
        for s in 0..nb {
            let i = nb - 1 - s;
            let (ids, _) = vp.prof[vp.bidx[i]].as_ref().expect("profile");
            let mut side = ids.clone();
            side.reverse();
            pt.sides.push(side);
            let mut ch = vp.comb[(i + nb - 1) % nb].clone();
            ch.reverse();
            pt.chains.push(ch);
        }
        for s in 0..nb {
            // Corner s is chain s-1 = comb[i] with i = nb - s (mod nb): the run
            // after bevelled edge bidx[i], whose first sector has a face.
            let i = (nb - s) % nb;
            pt.corner_frame[s] = vp.hs[(vp.bidx[i] + 1) % k_n];
        }
        patch::fill(out, &pt, p.table);
    }
    let lo = cs.iter().copied().fold(1.0, f32::min);
    EdgePlanOut {
        clamp_factor: lo,
        clamped_edges,
        clamp_varies: cs.iter().any(|&c| c < 1.0 && c != lo),
    }
}

/// Interior points of a profile from node `l` to node `r` with centre `o`;
/// returns all `segments + 1` ids.
pub(super) fn profile_points(
    out: &mut Out<'_>,
    table: &ProfileTable,
    l: u32,
    r: u32,
    o: Point3,
) -> Vec<u32> {
    let seg = table.segments();
    let (pl, pr) = (out.pos[l as usize], out.pos[r as usize]);
    let (al, ar) = (sub(pl, o), sub(pr, o));
    let mut ids = Vec::with_capacity(seg + 1);
    ids.push(l);
    for j in 1..seg {
        let [x, y] = table.xy[j];
        let mut pos = add(o, add(scale(al, x), scale(ar, y)));
        if !pos.iter().all(|c| c.is_finite()) {
            pos = scale(add(pl, pr), 0.5);
        }
        let u = table.u[j];
        let rec = out.blend(&[(l, 1.0 - u), (r, u)]);
        ids.push(out.add_vertex(pos, &rec));
    }
    ids.push(r);
    ids
}
