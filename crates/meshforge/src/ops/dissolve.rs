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
//!   faces' outlines instead (the two edges join).
//! * [`limited_dissolve`]: dissolves the edges whose faces meet at less than
//!   `angle` (and that are not boundaries), then the two-edge vertices
//!   whose edges are within `angle` of a straight line.
//!
//! Corner layers (UVs) stay with the corners they were on: merged faces
//! reuse the outline's half-edges. Merged faces copy the face layers of the
//! region's first face (lowest id). Existing handles of untouched elements
//! stay valid; removed ones become tombstones.

use crate::handles::{EdgeId, FaceId, VertId};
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
    /// Regions or vertices left as they were (outline not a single loop,
    /// boundary vertices, or a face would get fewer than 3 corners).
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
/// marks faces taking part.
fn merge_regions(mesh: &mut Mesh, member: &[bool], dsu: &mut Dsu, res: &mut DissolveResult) {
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
        for &f in fs {
            for h in mesh.face_halfedges(FaceId(f)) {
                let t = mesh.he[h.index() ^ 1].face;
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
        let mut h = outline[0];
        loop {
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
    merge_regions(mesh, &member, &mut dsu, &mut res);
    res.removed_vertices = (mesh.dead_v - before_dead) as usize;
    res
}

/// Merges the faces on both sides of each of `edges` (see the module docs).
pub fn dissolve_edges(mesh: &mut Mesh, edges: &[EdgeId]) -> DissolveResult {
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
    merge_regions(mesh, &member, &mut dsu, &mut res);
    res.removed_vertices = (mesh.dead_v - before_dead) as usize;
    res
}

/// Takes two-edge vertices out of the outlines of their faces (their two
/// edges join), all in one rebuild of the faces they touch. A vertex stays
/// if a face would drop below 3 corners or its joined edge already exists.
/// Returns the vertices removed.
fn drop_two_edge_verts(mesh: &mut Mesh, cands: &[VertId]) -> usize {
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
    loop {
        let mut changed = false;
        let fs: Vec<FaceId> = cands
            .iter()
            .filter(|v| cand[v.index()])
            .flat_map(|&v| mesh.vertex_faces(v).collect::<Vec<_>>())
            .collect();
        for f in fs {
            let vs: Vec<VertId> = mesh.face_vertices(f).collect();
            let k = vs.iter().filter(|v| cand[v.index()]).count();
            if vs.len() - k < 3 {
                for v in vs {
                    if cand[v.index()] {
                        cand[v.index()] = false;
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
    let gone: Vec<VertId> = cands.iter().copied().filter(|v| cand[v.index()]).collect();
    if gone.is_empty() {
        return 0;
    }
    let mut faces: Vec<u32> = gone
        .iter()
        .flat_map(|&v| mesh.vertex_faces(v).map(|f| f.0).collect::<Vec<_>>())
        .collect();
    faces.sort_unstable();
    faces.dedup();
    // Each face: its loop minus the dropped vertices, and the corner
    // half-edge of every kept vertex (for its corner values).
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
    for &f in &faces {
        mesh.delete_face(FaceId(f), false).expect("live face");
    }
    for (f, vs, src) in plans {
        let nf = mesh.add_face(&vs).expect("outline of kept vertices");
        for (_, d) in &mut mesh.fattrs.layers {
            d.copy_value(f as usize, nf.index());
        }
        let hs: Vec<u32> = mesh.face_halfedges(nf).map(|h| h.0).collect();
        // add_face starts the loop at vs[0], like src.
        for (h, s) in hs.into_iter().zip(src) {
            if h != s {
                for (_, d) in &mut mesh.cattrs.layers {
                    d.copy_value(s as usize, h as usize);
                }
            }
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

/// Dissolves `verts` (see the module docs).
pub fn dissolve_verts(mesh: &mut Mesh, verts: &[VertId]) -> DissolveResult {
    let mut res = DissolveResult::default();
    let before_dead = mesh.dead_v;
    let mut two: Vec<VertId> = Vec::new();
    let mut fans: Vec<VertId> = Vec::new();
    for &v in verts {
        if !mesh.is_vertex_alive(v) || mesh.vertex_halfedge(v).is_none() {
            continue;
        }
        if mesh.valence(v) == 2 {
            two.push(v);
            continue;
        }
        if mesh.is_boundary_vertex(v) {
            res.skipped += 1;
            continue;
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
        merge_regions(mesh, &member, &mut dsu, &mut r);
        res.faces.extend(r.faces);
        res.removed_faces += r.removed_faces;
        res.skipped += r.skipped;
    }
    let dropped = drop_two_edge_verts(mesh, &two);
    res.skipped += two.len() - dropped;
    res.faces.retain(|&f| mesh.is_face_alive(f));
    res.removed_vertices = (mesh.dead_v - before_dead) as usize;
    res
}

/// Limited dissolve (see the module docs); `angle` in radians.
pub fn limited_dissolve(mesh: &mut Mesh, angle_limit: f32) -> DissolveResult {
    let fnorm = mesh.face_normals();
    let edges: Vec<EdgeId> = mesh
        .edges()
        .filter(|&e| {
            let (a, b) = (mesh.he[2 * e.index()].face, mesh.he[2 * e.index() + 1].face);
            a != NONE
                && b != NONE
                && a != b
                && angle(fnorm[a as usize], fnorm[b as usize]) < angle_limit
        })
        .collect();
    let mut res = dissolve_edges(mesh, &edges);
    let before_dead = mesh.dead_v;
    // Straight two-edge vertices.
    let straight: Vec<VertId> = mesh
        .vertices()
        .filter(|&v| {
            if mesh.valence(v) != 2 {
                return false;
            }
            let ns: Vec<VertId> = mesh.vertex_neighbors(v).collect();
            let p = mesh.position(v);
            let (d1, d2) = (sub(mesh.position(ns[0]), p), sub(p, mesh.position(ns[1])));
            length(d1) > 0.0 && length(d2) > 0.0 && dot(d1, d2) > 0.0 && angle(d1, d2) < angle_limit
        })
        .collect();
    drop_two_edge_verts(mesh, &straight);
    res.faces.retain(|&f| mesh.is_face_alive(f));
    res.removed_vertices += (mesh.dead_v - before_dead) as usize;
    res
}

#[cfg(test)]
mod tests;
