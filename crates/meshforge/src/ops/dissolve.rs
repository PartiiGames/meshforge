//! Dissolve: remove faces' shared edges, edges or vertices while keeping
//! the surface closed (Blender's Dissolve Faces / Edges / Vertices and
//! Limited Dissolve, written from its manual).
//!
//! * [`dissolve_faces`]: every connected region of the given faces (joined
//!   across edges between two given faces) becomes one face over the
//!   region's outline. Regions whose outline is not a single loop (a ring
//!   around a hole, or an outline touching itself) are left as they are.
//! * [`dissolve_edges`]: the faces on both sides of each given edge are
//!   merged (regions grow across the given edges only).
//! * [`dissolve_verts`]: the faces around each given inner vertex merge into
//!   one face without it; a vertex with two edges is taken out of its
//!   faces' outlines instead (the two edges join). On an open border the
//!   faces around the vertex merge and the border then runs past it.
//! * [`limited_dissolve`]: grows regions across the edges whose faces meet
//!   at less than `angle` (never boundaries), flattest first, keeping every
//!   region a disk, makes each one face, then removes the two-edge
//!   vertices whose edges are within `angle` of a straight line.
//!   [`limited_dissolve_with`] also keeps the borders that a [`Delimit`]
//!   names: material changes, seams, sharp edges, UV island borders.
//!
//! Corner layers (UVs) stay with the corners they were on: merged faces
//! reuse the outline's half-edges. Merged faces copy the face layers of the
//! region's first face (lowest id). Existing handles of untouched elements
//! stay valid; removed ones become tombstones.

use crate::attr::{AttrDomain, MATERIAL, NORMAL, SHARP_FACE, TANGENT};
use crate::handles::{EdgeId, FaceId, HalfEdgeId, VertId};
use crate::math::{angle, dot, length, sub};
use crate::mesh::{Mesh, DEAD, NONE};

/// What a dissolve did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DissolveResult {
    /// Faces made by merging (one per merged region).
    pub faces: Vec<FaceId>,
    /// Faces removed (merged away).
    pub removed_faces: usize,
    /// Vertices removed.
    pub removed_vertices: usize,
    /// Regions left as they were (outline not a single loop);
    /// [`dissolve_verts`]: given vertices left (such an outline, a vertex
    /// where separate groups of faces touch, or a face would get fewer than
    /// 3 corners), each counted once.
    pub skipped: usize,
}

struct Dsu(Vec<u32>);
impl Dsu {
    fn find(&mut self, mut x: u32) -> u32 {
        while self.0[x as usize] != x {
            let p = self.0[self.0[x as usize] as usize];
            self.0[x as usize] = p;
            x = p;
        }
        x
    }
    fn union(&mut self, a: u32, b: u32) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            let (lo, hi) = (a.min(b), a.max(b));
            self.0[hi as usize] = lo;
        }
    }
}

/// Merges each region (faces with the same root) into one face. `member`
/// marks faces taking part. An outline edge on an open border is made anew
/// and gets the old one's corner values, seam and sharp flag; with `old`
/// (meshforge 0.6.0) it gets none of them.
fn merge_regions(
    mesh: &mut Mesh,
    member: &[bool],
    dsu: &mut Dsu,
    res: &mut DissolveResult,
    old: bool,
) {
    let nf = mesh.f_he.len();
    // Faces per region, in face order (the root is the lowest id).
    let mut groups: Vec<(u32, Vec<u32>)> = Vec::new();
    let mut slot: Vec<u32> = vec![NONE; nf];
    for f in 0..nf {
        if !member[f] || mesh.f_he[f] == DEAD {
            continue;
        }
        let r = dsu.find(f as u32) as usize;
        if slot[r] == NONE {
            slot[r] = groups.len() as u32;
            groups.push((r as u32, Vec::new()));
        }
        groups[slot[r] as usize].1.push(f as u32);
    }
    let mut in_region: Vec<u32> = vec![NONE; nf];
    for (gi, (_, fs)) in groups.iter().enumerate() {
        for &f in fs {
            in_region[f as usize] = gi as u32;
        }
    }
    for (gi, (root, fs)) in groups.iter().enumerate() {
        if fs.len() < 2 {
            continue;
        }
        let gi = gi as u32;
        // Outline half-edges: in the region, twin outside it.
        let mut outline: Vec<u32> = Vec::new();
        let mut open = false;
        for &f in fs {
            for h in mesh.face_halfedges(FaceId(f)) {
                let t = mesh.he[h.index() ^ 1].face;
                open |= t == NONE && !old;
                if t == NONE || t as usize >= nf || in_region[t as usize] != gi {
                    outline.push(h.0);
                }
            }
        }
        if outline.len() < 3 {
            res.skipped += 1;
            continue;
        }
        // Chain the outline: each outline half-edge's successor is the
        // outline half-edge leaving its end vertex. A vertex with two
        // outgoing outline half-edges means the outline touches itself.
        let mut next_of: std::collections::HashMap<u32, u32> = std::collections::HashMap::new();
        let mut bad = false;
        for &h in &outline {
            let from = mesh.he[h as usize].from;
            if next_of.insert(from, h).is_some() {
                bad = true;
                break;
            }
        }
        if bad {
            res.skipped += 1;
            continue;
        }
        let mut verts: Vec<VertId> = Vec::with_capacity(outline.len());
        // The outline in order, where some of it is made anew.
        let mut order: Vec<u32> = Vec::new();
        let mut h = outline[0];
        loop {
            if open {
                order.push(h);
            }
            verts.push(VertId(mesh.he[h as usize].from));
            let to = mesh.he[h as usize ^ 1].from;
            match next_of.get(&to) {
                Some(&n) => h = n,
                None => {
                    bad = true;
                    break;
                }
            }
            if h == outline[0] || verts.len() > outline.len() {
                break;
            }
        }
        if bad || verts.len() != outline.len() {
            // Several loops (a hole) or a broken chain.
            res.skipped += 1;
            continue;
        }
        let root = *root;
        let marks: Vec<(bool, bool)> = if open && (mesh.has_seams() || mesh.has_sharp()) {
            let id = |h: u32| EdgeId(h >> 1);
            order
                .iter()
                .map(|&h| (mesh.is_seam(id(h)), mesh.is_sharp(id(h))))
                .collect()
        } else {
            Vec::new()
        };
        let mut inner: Vec<u32> = Vec::new();
        for &f in fs {
            inner.extend(mesh.face_vertices(FaceId(f)).map(|v| v.0));
            mesh.delete_face(FaceId(f), false).expect("live face");
        }
        match mesh.add_face(&verts) {
            Ok(nf) => {
                for (_, d) in &mut mesh.fattrs.layers {
                    d.copy_value(root as usize, nf.index());
                }
                let hs: Vec<u32> = match open {
                    true => mesh.face_halfedges(nf).map(|h| h.0).collect(),
                    false => Vec::new(),
                };
                for (i, (h, &s)) in hs.into_iter().zip(&order).enumerate() {
                    if h == s {
                        continue;
                    }
                    for (_, d) in &mut mesh.cattrs.layers {
                        d.copy_value(s as usize, h as usize);
                    }
                    let (seam, sharp) = marks.get(i).copied().unwrap_or_default();
                    if seam {
                        mesh.set_seam(EdgeId(h >> 1), true);
                    }
                    if sharp {
                        mesh.set_sharp(EdgeId(h >> 1), true);
                    }
                }
                res.faces.push(nf);
                res.removed_faces += fs.len();
            }
            Err(_) => {
                // Cannot happen for a simple outline of boundary vertices;
                // the region's faces are gone, so report it.
                res.removed_faces += fs.len();
                res.skipped += 1;
            }
        }
        // Vertices inside the region are left without edges: remove them.
        inner.sort_unstable();
        inner.dedup();
        for v in inner {
            if mesh.v_he[v as usize] == NONE {
                mesh.delete_isolated_vertex(VertId(v)).expect("isolated");
            }
        }
    }
}

/// Merges each connected region of `faces` into one face (see the module docs).
pub fn dissolve_faces(mesh: &mut Mesh, faces: &[FaceId]) -> DissolveResult {
    dissolve_faces_as(mesh, faces, false)
}

/// [`dissolve_faces`]; `old`: as meshforge 0.6.0 did, which lost corner
/// values, seams and sharp marks along open borders.
pub(crate) fn dissolve_faces_as(mesh: &mut Mesh, faces: &[FaceId], old: bool) -> DissolveResult {
    let nf = mesh.f_he.len();
    let mut member = vec![false; nf];
    for &f in faces {
        if mesh.is_face_alive(f) {
            member[f.index()] = true;
        }
    }
    let mut dsu = Dsu((0..nf as u32).collect());
    for e in 0..mesh.he.len() / 2 {
        let (a, b) = (mesh.he[2 * e].face, mesh.he[2 * e + 1].face);
        if mesh.he[2 * e].from != DEAD
            && a != NONE
            && b != NONE
            && member[a as usize]
            && member[b as usize]
        {
            dsu.union(a, b);
        }
    }
    let before_dead = mesh.dead_v;
    let mut res = DissolveResult::default();
    merge_regions(mesh, &member, &mut dsu, &mut res, old);
    res.removed_vertices = (mesh.dead_v - before_dead) as usize;
    res
}

/// Merges the faces on both sides of each of `edges` (see the module docs).
pub fn dissolve_edges(mesh: &mut Mesh, edges: &[EdgeId]) -> DissolveResult {
    dissolve_edges_as(mesh, edges, false)
}

/// [`dissolve_edges`]; `old`: see [`dissolve_faces_as`].
pub(crate) fn dissolve_edges_as(mesh: &mut Mesh, edges: &[EdgeId], old: bool) -> DissolveResult {
    let nf = mesh.f_he.len();
    let mut member = vec![false; nf];
    let mut dsu = Dsu((0..nf as u32).collect());
    for &e in edges {
        if !mesh.is_edge_alive(e) {
            continue;
        }
        let (a, b) = (mesh.he[2 * e.index()].face, mesh.he[2 * e.index() + 1].face);
        if a == NONE || b == NONE || a == b {
            continue;
        }
        member[a as usize] = true;
        member[b as usize] = true;
        dsu.union(a, b);
    }
    let before_dead = mesh.dead_v;
    let mut res = DissolveResult::default();
    merge_regions(mesh, &member, &mut dsu, &mut res, old);
    res.removed_vertices = (mesh.dead_v - before_dead) as usize;
    res
}

/// Takes two-edge vertices out of the outlines of their faces (their two
/// edges join), all in one rebuild of the faces they touch. A vertex stays
/// if a face would drop below 3 corners or its joined edge already exists.
/// Returns the vertices removed; rebuilt faces in `kept` are replaced by
/// their new ids. With `old` (meshforge 0.6.0) only joined edges keep seams
/// and sharp marks.
fn drop_two_edge_verts(mesh: &mut Mesh, cands: &[VertId], kept: &mut [FaceId], old: bool) -> usize {
    let nv = mesh.v_he.len();
    let mut cand = vec![false; nv];
    for &v in cands {
        if mesh.is_vertex_alive(v) && mesh.valence(v) == 2 {
            let ns: Vec<VertId> = mesh.vertex_neighbors(v).collect();
            if ns[0] != ns[1] && mesh.find_halfedge(ns[0], ns[1]).is_none() {
                cand[v.index()] = true;
            }
        }
    }
    // Faces must keep 3 corners: drop candidates of faces that would not.
    // Each face around a candidate is checked once, in the order the
    // candidates first reach it (a large n-gon with many candidates is
    // walked once, not once per candidate). One pass is enough: a face
    // that keeps 3 corners still does after other faces clear candidates
    // (that only adds corners), and a face that clears its candidates
    // keeps all its corners.
    let mut seen = vec![false; mesh.f_he.len()];
    let mut fs: Vec<FaceId> = Vec::new();
    for &v in cands {
        if !cand[v.index()] {
            continue;
        }
        for f in mesh.vertex_faces(v) {
            if !seen[f.index()] {
                seen[f.index()] = true;
                fs.push(f);
            }
        }
    }
    drop(seen);
    for f in fs {
        let (mut n, mut k) = (0usize, 0usize);
        for v in mesh.face_vertices(f) {
            n += 1;
            k += cand[v.index()] as usize;
        }
        if n - k < 3 {
            for h in mesh.face_halfedges(f) {
                cand[mesh.he[h.index()].from as usize] = false;
            }
        }
    }
    // Each face: its loop minus the dropped vertices, and the corner
    // half-edge of every kept vertex (for its corner values). A joined
    // edge (across a run of dropped vertices) must not exist already nor be
    // made twice in one direction (two runs between the same two vertices):
    // the run's first vertex stays then, and the plans are made again.
    let (gone, faces, plans) = loop {
        let gone: Vec<VertId> = cands.iter().copied().filter(|v| cand[v.index()]).collect();
        if gone.is_empty() {
            return 0;
        }
        let mut faces: Vec<u32> = Vec::with_capacity(2 * gone.len());
        for &v in &gone {
            faces.extend(mesh.vertex_faces(v).map(|f| f.0));
        }
        faces.sort_unstable();
        faces.dedup();
        let plans: Vec<(u32, Vec<VertId>, Vec<u32>)> = faces
            .iter()
            .map(|&f| {
                let hs: Vec<u32> = mesh
                    .face_halfedges(FaceId(f))
                    .map(|h| h.0)
                    .filter(|&h| !cand[mesh.he[h as usize].from as usize])
                    .collect();
                let vs = hs
                    .iter()
                    .map(|&h| VertId(mesh.he[h as usize].from))
                    .collect();
                (f, vs, hs)
            })
            .collect();
        // (from, to, first dropped vertex) of every joined edge.
        let mut joined: Vec<(u32, u32, u32)> = Vec::new();
        for (_, _, hs) in &plans {
            for (i, &h) in hs.iter().enumerate() {
                let to = mesh.to_vertex(HalfEdgeId(h));
                if cand[to.index()] {
                    let w = mesh.he[hs[(i + 1) % hs.len()] as usize].from;
                    joined.push((mesh.he[h as usize].from, w, to.0));
                }
            }
        }
        joined.sort_unstable();
        let mut clash = false;
        for (i, &(u, w, d)) in joined.iter().enumerate() {
            let twice = i > 0 && joined[i - 1].0 == u && joined[i - 1].1 == w;
            if twice || mesh.find_halfedge(VertId(u), VertId(w)).is_some() {
                cand[d as usize] = false;
                clash = true;
            }
        }
        if !clash {
            break (gone, faces, plans);
        }
    };
    // Edges that stay seams (sharp): every edge of the run they replace was
    // a marked seam (sharp).
    let mut seam_joins: Vec<(VertId, VertId)> = Vec::new();
    let mut sharp_joins: Vec<(VertId, VertId)> = Vec::new();
    if mesh.has_seams() || mesh.has_sharp() {
        for (_, _, hs) in &plans {
            for &h in hs {
                // (An edge on an open border is made anew even when no
                // vertex of it goes, so every edge is looked at.)
                let mut g = HalfEdgeId(h);
                if old && !cand[mesh.to_vertex(g).index()] {
                    continue;
                }
                let (mut seam, mut sharp) = (true, true);
                loop {
                    seam &= mesh.is_seam(g.edge());
                    sharp &= mesh.is_sharp(g.edge());
                    g = mesh.next(g);
                    if !cand[mesh.from_vertex(g).index()] {
                        break;
                    }
                }
                let pair = (mesh.from_vertex(HalfEdgeId(h)), mesh.from_vertex(g));
                if seam {
                    seam_joins.push(pair);
                }
                if sharp {
                    sharp_joins.push(pair);
                }
            }
        }
    }
    // The faces as they are, to put back if a rebuilt one is refused.
    let originals: Vec<(u32, Vec<VertId>, Vec<u32>)> = faces
        .iter()
        .map(|&f| {
            let hs: Vec<u32> = mesh.face_halfedges(FaceId(f)).map(|h| h.0).collect();
            let vs = hs
                .iter()
                .map(|&h| VertId(mesh.he[h as usize].from))
                .collect();
            (f, vs, hs)
        })
        .collect();
    for &f in &faces {
        mesh.delete_face(FaceId(f), false).expect("live face");
    }
    let mut added: Vec<FaceId> = Vec::with_capacity(plans.len());
    for (f, vs, src) in &plans {
        match mesh.add_face(vs) {
            Ok(nf) => {
                copy_face_values(mesh, *f, nf, src);
                added.push(nf);
            }
            Err(_) => {
                // Not expected after the checks above: put the faces back
                // as they were (new ids, same values) and drop nothing.
                for nf in added {
                    mesh.delete_face(nf, false).expect("just added");
                }
                let back: Vec<FaceId> = originals
                    .iter()
                    .map(|(f, vs, src)| {
                        let nf = mesh.add_face(vs).expect("the original outline");
                        copy_face_values(mesh, *f, nf, src);
                        nf
                    })
                    .collect();
                remap_faces(&faces, &back, kept);
                return 0;
            }
        }
    }
    remap_faces(&faces, &added, kept);
    for (u, w) in seam_joins {
        if let Some(h) = mesh.find_halfedge(u, w) {
            mesh.set_seam(h.edge(), true);
        }
    }
    for (u, w) in sharp_joins {
        if let Some(h) = mesh.find_halfedge(u, w) {
            mesh.set_sharp(h.edge(), true);
        }
    }
    let mut n = 0;
    for v in gone {
        if mesh.is_vertex_alive(v) && mesh.vertex_halfedge(v).is_none() {
            mesh.delete_isolated_vertex(v).expect("isolated");
            n += 1;
        }
    }
    n
}

/// Replaces each face of `kept` found in `old` (sorted) by the face at the
/// same place in `new`.
fn remap_faces(old: &[u32], new: &[FaceId], kept: &mut [FaceId]) {
    for k in kept.iter_mut() {
        if let Ok(i) = old.binary_search(&k.0) {
            *k = new[i];
        }
    }
}

/// Copies face `f`'s face values onto `nf` and the corner values of the
/// half-edges `src` onto `nf`'s corners (`nf`'s loop starts like `src`).
fn copy_face_values(mesh: &mut Mesh, f: u32, nf: FaceId, src: &[u32]) {
    for (_, d) in &mut mesh.fattrs.layers {
        d.copy_value(f as usize, nf.index());
    }
    let hs: Vec<u32> = mesh.face_halfedges(nf).map(|h| h.0).collect();
    for (h, &s) in hs.into_iter().zip(src) {
        if h != s {
            for (_, d) in &mut mesh.cattrs.layers {
                d.copy_value(s as usize, h as usize);
            }
        }
    }
}

/// Dissolves `verts` (see the module docs).
pub fn dissolve_verts(mesh: &mut Mesh, verts: &[VertId]) -> DissolveResult {
    dissolve_verts_as(mesh, verts, false)
}

/// [`dissolve_verts`]; `old`: see [`dissolve_faces_as`]. A vertex with three
/// or more edges on an open border stays then, too.
pub(crate) fn dissolve_verts_as(mesh: &mut Mesh, verts: &[VertId], old: bool) -> DissolveResult {
    let mut res = DissolveResult::default();
    let before_dead = mesh.dead_v;
    let mut two: Vec<VertId> = Vec::new();
    let mut fans: Vec<VertId> = Vec::new();
    let mut given: Vec<VertId> = verts.to_vec();
    given.sort_unstable();
    given.dedup();
    given.retain(|&v| mesh.is_vertex_alive(v) && mesh.vertex_halfedge(v).is_some());
    for &v in verts {
        if !mesh.is_vertex_alive(v) || mesh.vertex_halfedge(v).is_none() {
            continue;
        }
        if mesh.valence(v) == 2 {
            two.push(v);
            continue;
        }
        if mesh.is_boundary_vertex(v) {
            // One gap: merging the fan leaves the vertex with its two border
            // edges. With several gaps (faces touching only there) it stays.
            let gaps = mesh
                .vertex_outgoing(v)
                .filter(|h| mesh.he[h.index()].face == NONE)
                .count();
            if gaps != 1 || old {
                continue;
            }
            two.push(v);
        }
        fans.push(v);
    }
    // All fans in one pass: the faces around a vertex join one region
    // (touching fans make one region together).
    if !fans.is_empty() {
        let nf = mesh.f_he.len();
        let mut member = vec![false; nf];
        let mut dsu = Dsu((0..nf as u32).collect());
        for &v in &fans {
            let mut first = NONE;
            for f in mesh.vertex_faces(v) {
                member[f.index()] = true;
                if first == NONE {
                    first = f.0;
                } else {
                    dsu.union(first, f.0);
                }
            }
        }
        let mut r = DissolveResult::default();
        merge_regions(mesh, &member, &mut dsu, &mut r, old);
        res.faces.extend(r.faces);
        res.removed_faces += r.removed_faces;
    }
    drop_two_edge_verts(mesh, &two, &mut res.faces, old);
    res.skipped = given.iter().filter(|&&v| mesh.is_vertex_alive(v)).count();
    res.faces.retain(|&f| mesh.is_face_alive(f));
    res.removed_vertices = (mesh.dead_v - before_dead) as usize;
    res
}

/// Borders a limited dissolve keeps ([`limited_dissolve_with`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Delimit {
    /// Between faces of different materials.
    pub material: bool,
    /// Marked UV seams.
    pub seam: bool,
    /// Marked sharp edges and the borders of flat-shaded faces.
    pub sharp: bool,
    /// Where a corner layer (UVs, colours) differs between the two sides.
    pub uv: bool,
}

/// [`limited_dissolve_with`] without delimits.
pub fn limited_dissolve(mesh: &mut Mesh, angle_limit: f32) -> DissolveResult {
    limited_dissolve_with(mesh, angle_limit, &Delimit::default())
}

/// Which edges `d` keeps, by edge slot; empty when `d` names nothing.
fn delimited(mesh: &Mesh, d: &Delimit) -> Vec<bool> {
    if *d == Delimit::default() {
        return Vec::new();
    }
    let layer = |name: &str| mesh.attr(AttrDomain::Face, name).and_then(|a| a.as_i32());
    let mats = layer(MATERIAL).filter(|_| d.material);
    let flat = layer(SHARP_FACE).filter(|_| d.sharp);
    (0..mesh.he.len() / 2)
        .map(|e| {
            let (h, t) = (mesh.he[2 * e], mesh.he[2 * e + 1]);
            if h.from == DEAD {
                return false;
            }
            let id = EdgeId(e as u32);
            if d.seam && mesh.is_seam(id) || d.sharp && mesh.is_sharp(id) {
                return true;
            }
            if h.face == NONE || t.face == NONE {
                return false;
            }
            let (f, g) = (h.face as usize, t.face as usize);
            if mats.is_some_and(|m| m[f] != m[g]) || flat.is_some_and(|x| x[f] != x[g]) {
                return true;
            }
            // Both ends, each seen from both faces.
            let ends = [(2 * e, t.next as usize), (h.next as usize, 2 * e + 1)];
            d.uv && mesh.cattrs.layers.iter().any(|(n, l)| {
                n != NORMAL && n != TANGENT && ends.iter().any(|&(a, b)| !l.values_equal(a, b))
            })
        })
        .collect()
}

/// True if a UV layer turns at the corner of outgoing half-edge `h`: the
/// value there is not between its neighbours' (to a 1000th of their
/// distance).
fn corner_bends(mesh: &Mesh, h: HalfEdgeId) -> bool {
    let x = mesh.he[h.index()];
    if x.face == NONE {
        return false;
    }
    mesh.cattrs.layers.iter().any(|(_, l)| {
        let Some(uv) = l.as_vec2() else { return false };
        let p = uv[h.index()];
        let sub = |q: [f32; 2]| [(q[0] - p[0]) as f64, (q[1] - p[1]) as f64];
        let (a, b) = (sub(uv[x.next as usize]), sub(uv[x.prev as usize]));
        let (cross, dot) = (a[0] * b[1] - a[1] * b[0], a[0] * b[0] + a[1] * b[1]);
        let (d0, d1) = (b[0] - a[0], b[1] - a[1]);
        dot > 0.0 || cross.abs() > 1e-3 * (d0 * d0 + d1 * d1)
    })
}

/// Limited dissolve keeping the borders `delimit` names; `angle_limit` in
/// radians. A straight two-edge vertex where such a border starts or ends,
/// or (with `uv`) where a UV border bends, stays too.
///
/// Faces grow into regions greedily, the flattest edges first (ties by edge
/// id): an edge whose two faces meet at less than `angle_limit` joins their
/// regions if the regions' area-weighted normals also differ by less than
/// `angle_limit` (so a gently curving surface does not merge into one
/// warped face) and the result is still a disk, that is, the two regions
/// touch along one connected path of edges and nowhere else (the Euler
/// characteristic of what they share is 1; no ring or pinched region,
/// which could not become a face). Each region becomes one face; then
/// straight two-edge vertices go.
pub fn limited_dissolve_with(
    mesh: &mut Mesh,
    angle_limit: f32,
    delimit: &Delimit,
) -> DissolveResult {
    limited_dissolve_as(mesh, angle_limit, delimit, false)
}

/// [`limited_dissolve_with`]; `old`: see [`dissolve_faces_as`].
pub(crate) fn limited_dissolve_as(
    mesh: &mut Mesh,
    angle_limit: f32,
    delimit: &Delimit,
    old: bool,
) -> DissolveResult {
    let keep = delimited(mesh, delimit);
    let fnorm = mesh.face_normals();
    let nf = mesh.f_he.len();
    // Area-weighted normal sum per region (f64: the same on every target).
    let mut rnorm: Vec<[f64; 3]> = (0..nf)
        .map(|f| {
            if mesh.f_he[f] == DEAD {
                return [0.0; 3];
            }
            let a = mesh.face_area(FaceId(f as u32)) as f64;
            let n = fnorm[f];
            [n[0] as f64 * a, n[1] as f64 * a, n[2] as f64 * a]
        })
        .collect();
    let rangle = |x: [f64; 3], y: [f64; 3]| -> f64 {
        let d = x[0] * y[0] + x[1] * y[1] + x[2] * y[2];
        let c = [
            x[1] * y[2] - x[2] * y[1],
            x[2] * y[0] - x[0] * y[2],
            x[0] * y[1] - x[1] * y[0],
        ];
        (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt().atan2(d)
    };
    let mut cand: Vec<(f32, u32)> = mesh
        .edges()
        .filter_map(|e| {
            let (a, b) = (mesh.he[2 * e.index()].face, mesh.he[2 * e.index() + 1].face);
            if a == NONE || b == NONE || a == b || keep.get(e.index()) == Some(&true) {
                return None;
            }
            let t = angle(fnorm[a as usize], fnorm[b as usize]);
            (t < angle_limit).then_some((t, e.raw()))
        })
        .collect();
    drop(fnorm);
    cand.sort_unstable_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
    let mut dsu = Dsu((0..nf as u32).collect());
    // Region member lists: `next` links faces from the root (its head).
    let mut next: Vec<u32> = vec![NONE; nf];
    let mut tail: Vec<u32> = (0..nf as u32).collect();
    // Corners per region, the cost of scanning it.
    let mut size: Vec<u32> = (0..nf)
        .map(|f| match mesh.f_he[f] {
            DEAD => 0,
            _ => mesh.face_degree(FaceId(f as u32)) as u32,
        })
        .collect();
    let mut stamp: Vec<u32> = vec![0; mesh.v_he.len()];
    let mut round = 0u32;
    // Region pairs the disk check refused, with both regions' versions
    // then (a region's version goes up when it grows): the same pair is
    // not scanned again until one of them changes.
    let mut version: Vec<u32> = vec![0; nf];
    let mut refused: std::collections::HashSet<(u32, u32, u32, u32)> =
        std::collections::HashSet::new();
    for &(_, e) in &cand {
        let (a, b) = (
            mesh.he[2 * e as usize].face,
            mesh.he[2 * e as usize + 1].face,
        );
        let (ra, rb) = (dsu.find(a), dsu.find(b));
        if ra == rb || rangle(rnorm[ra as usize], rnorm[rb as usize]) >= angle_limit as f64 {
            continue;
        }
        let (lo, hi) = (ra.min(rb), ra.max(rb));
        let key = (lo, hi, version[lo as usize], version[hi as usize]);
        if refused.contains(&key) {
            continue;
        }
        // Scan the smaller region: shared edges (its half-edges whose twin
        // is in the other region) and shared vertices.
        let (small, big) = if size[ra as usize] <= size[rb as usize] {
            (ra, rb)
        } else {
            (rb, ra)
        };
        round += 1;
        let (mut es, mut vs) = (0i64, 0i64);
        let mut f = small;
        while f != NONE {
            for h in mesh.face_halfedges(FaceId(f)) {
                let t = mesh.he[h.index() ^ 1].face;
                if t != NONE && dsu.find(t) == big {
                    es += 1;
                }
                let v = mesh.he[h.index()].from;
                if stamp[v as usize] != round {
                    stamp[v as usize] = round;
                    let touches = mesh
                        .vertex_outgoing(VertId(v))
                        .filter_map(|o| mesh.face(o))
                        .any(|g| dsu.find(g.0) == big);
                    vs += touches as i64;
                }
            }
            f = next[f as usize];
        }
        if vs - es != 1 {
            refused.insert(key);
            continue;
        }
        dsu.union(ra, rb);
        let (root, other) = (lo, hi);
        version[root as usize] += 1;
        next[tail[root as usize] as usize] = other;
        tail[root as usize] = tail[other as usize];
        size[root as usize] += size[other as usize];
        let o = rnorm[other as usize];
        let r = &mut rnorm[root as usize];
        for k in 0..3 {
            r[k] += o[k];
        }
    }
    drop((next, tail, size, stamp, cand, rnorm, version, refused));
    // Every face takes part (single-face regions stay as they are).
    let member = vec![true; nf];
    let before_dead = mesh.dead_v;
    let mut res = DissolveResult::default();
    merge_regions(mesh, &member, &mut dsu, &mut res, old);
    res.removed_vertices = (mesh.dead_v - before_dead) as usize;
    let before_dead = mesh.dead_v;
    // Straight two-edge vertices.
    let keep = delimited(mesh, delimit);
    let bends = |v: VertId| -> bool {
        if keep.is_empty() {
            return false;
        }
        let hs: Vec<HalfEdgeId> = mesh.vertex_outgoing(v).collect();
        let k = |h: HalfEdgeId| keep.get(h.edge().index()) == Some(&true);
        if k(hs[0]) != k(hs[1]) {
            return true;
        }
        delimit.uv && k(hs[0]) && hs.iter().any(|&h| corner_bends(mesh, h))
    };
    let straight: Vec<VertId> = mesh
        .vertices()
        .filter(|&v| {
            if mesh.valence(v) != 2 {
                return false;
            }
            if bends(v) {
                return false;
            }
            let ns: Vec<VertId> = mesh.vertex_neighbors(v).collect();
            let p = mesh.position(v);
            let (d1, d2) = (sub(mesh.position(ns[0]), p), sub(p, mesh.position(ns[1])));
            length(d1) > 0.0 && length(d2) > 0.0 && dot(d1, d2) > 0.0 && angle(d1, d2) < angle_limit
        })
        .collect();
    drop_two_edge_verts(mesh, &straight, &mut res.faces, old);
    res.faces.retain(|&f| mesh.is_face_alive(f));
    res.removed_vertices += (mesh.dead_v - before_dead) as usize;
    res
}

#[cfg(test)]
mod tests;
