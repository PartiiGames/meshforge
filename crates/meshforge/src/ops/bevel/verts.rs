//! Vertex bevel planning.
//!
//! Each selected vertex is cut off: every incident edge gets a node at the
//! bevel distance from the vertex, every face corner at the vertex is
//! replaced by a profile from one node to the next (in that face's plane,
//! with the vertex as control point), and the hole is filled by a vertex
//! patch whose sides are those profiles. Across a boundary gap the patch
//! side is a straight boundary edge.

use super::assemble::Out;
use super::edges::{profile_points, CLAMP_MARGIN};
use super::patch::{self, Patch};
use super::profile::ProfileTable;
use crate::math::{add, length, scale, sub, Point3};
use crate::mesh::NONE;

pub(super) struct VertBevel<'a> {
    pub(super) sel: &'a [bool],
    /// Distance along each incident edge, per edge slot and end, at full width.
    pub(super) dist: &'a dyn Fn(usize, u32) -> f32,
    pub(super) table: &'a ProfileTable,
    pub(super) clamp: bool,
}

struct VPlan {
    v: u32,
    hs: Vec<u32>,
    t: Vec<f32>,
    nodes: Vec<u32>,
    /// Per face sector: profile ids (from node k to node k+1) and centre.
    prof: Vec<Option<(Vec<u32>, Point3)>>,
}

pub(super) fn plan(out: &mut Out<'_>, p: &VertBevel<'_>) -> f32 {
    let m = out.m;
    let nv = m.vertex_slots();
    let seg = p.table.segments();
    let elen = |e: usize| {
        length(sub(
            m.pos[m.he[2 * e].from as usize],
            m.pos[m.he[2 * e + 1].from as usize],
        ))
    };
    let mut plans: Vec<VPlan> = Vec::new();
    let mut plan_of = vec![NONE; nv];
    for v in 0..nv as u32 {
        if !p.sel[v as usize] || m.v_he[v as usize] >= crate::mesh::DEAD {
            continue;
        }
        let hs: Vec<u32> = m.vertex_outgoing(crate::VertId(v)).map(|h| h.0).collect();
        if !hs.iter().any(|&h| m.he[h as usize].face != NONE) {
            continue;
        }
        let t = hs.iter().map(|&h| (p.dist)((h >> 1) as usize, v)).collect();
        plan_of[v as usize] = plans.len() as u32;
        let k_n = hs.len();
        plans.push(VPlan {
            v,
            hs,
            t,
            nodes: vec![NONE; k_n],
            prof: vec![None; k_n],
        });
    }
    let mut c = 1.0f32;
    if p.clamp {
        let mut along = vec![0.0f32; m.halfedge_slots()];
        for vp in &plans {
            for (k, &h) in vp.hs.iter().enumerate() {
                along[h as usize] = vp.t[k];
            }
        }
        for e in 0..m.halfedge_slots() / 2 {
            let s = along[2 * e] + along[2 * e + 1];
            if s > 1e-12 {
                c = c.min(CLAMP_MARGIN * elen(e) / s);
            }
        }
    }
    for vp in plans.iter_mut() {
        let pv = m.pos[vp.v as usize];
        for (k, &h) in vp.hs.iter().enumerate() {
            let w = m.he[(h ^ 1) as usize].from;
            let l = elen((h >> 1) as usize);
            let t = c * vp.t[k];
            let f = if l > 0.0 {
                (t / l).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let pos = add(pv, scale(sub(m.pos[w as usize], pv), f));
            vp.nodes[k] = out.add_vertex(pos, &[(vp.v, 1.0 - f), (w, f)]);
        }
        out.removed[vp.v as usize] = true;
        let k_n = vp.hs.len();
        for k in 0..k_n {
            let k1 = (k + 1) % k_n;
            if m.he[vp.hs[k1] as usize].face == NONE {
                continue;
            }
            let (a, b) = (vp.nodes[k], vp.nodes[k1]);
            let o = sub(add(out.pos[a as usize], out.pos[b as usize]), pv);
            let ids = profile_points(out, p.table, a, b, o);
            vp.prof[k] = Some((ids, o));
        }
    }
    // Original faces.
    for f in 0..m.face_slots() {
        if m.f_he[f] == crate::mesh::DEAD {
            continue;
        }
        let mut verts = Vec::new();
        let mut frames = Vec::new();
        for h in m.face_halfedges(crate::FaceId(f as u32)) {
            let h = h.0;
            let v = m.he[h as usize].from;
            if plan_of[v as usize] == NONE {
                verts.push(v);
                frames.push(h);
                continue;
            }
            let vp = &plans[plan_of[v as usize] as usize];
            let k_n = vp.hs.len();
            let kp = vp.hs.iter().position(|&x| x == h).expect("h leaves v");
            let s = (kp + k_n - 1) % k_n;
            let (ids, _) = vp.prof[s].as_ref().expect("face sector has a profile");
            verts.extend_from_slice(ids);
            frames.extend(std::iter::repeat_n(h, seg + 1));
        }
        out.push_face(&verts, &frames, f as u32);
    }
    // Patches.
    for vp in &plans {
        let k_n = vp.hs.len();
        let faces: Vec<usize> = (0..k_n).filter(|&k| vp.prof[k].is_some()).collect();
        let nfs = faces.len();
        let has_gap = nfs < k_n;
        if nfs == 0 || (nfs == 1 && has_gap) {
            continue;
        }
        // Patch order = reverse rotation.
        let order: Vec<usize> = faces.iter().rev().copied().collect();
        let mut pt = Patch {
            sides: Vec::with_capacity(nfs),
            chains: Vec::with_capacity(nfs),
            centers: Vec::with_capacity(nfs),
            corner_frame: vec![0; nfs],
            e: p.table.e,
        };
        for (s, &k) in order.iter().enumerate() {
            let (ids, o) = vp.prof[k].as_ref().expect("profile");
            let mut side = ids.clone();
            side.reverse();
            pt.sides.push(side);
            pt.centers.push(*o);
            // From node k back (against rotation) to the next face sector's end.
            let next = order[(s + 1) % nfs];
            let mut ch = vec![vp.nodes[k]];
            let mut j = k;
            while j != (next + 1) % k_n {
                j = (j + k_n - 1) % k_n;
                ch.push(vp.nodes[j]);
            }
            pt.chains.push(ch);
        }
        for s in 0..nfs {
            // Corner s sits at the start of side s: node k+1 of sector order[s].
            pt.corner_frame[s] = vp.hs[(order[s] + 1) % k_n];
        }
        patch::fill(out, &pt, p.table);
    }
    c
}
