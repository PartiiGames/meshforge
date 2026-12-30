//! Merge by distance: weld vertices closer than a threshold.
//!
//! 1. Vertices are binned into a uniform grid of cells (side `2 * distance`,
//!    grown if the bounding box would need more than 2^20 cells per axis).
//!    Cells get a linear key; a radix sort groups each cell's vertices.
//! 2. Candidate pairs are found within a cell and between each cell and its 13
//!    "forward" neighbours (two-pointer walks over the sorted cell keys, no
//!    hash map), and every pair within `distance` is joined in a union-find.
//!    Merging is therefore transitive: a chain of close vertices becomes one.
//! 3. Each cluster collapses onto its lowest-slot vertex (position, vertex
//!    layers and skin weights come from that vertex). Faces are re-emitted
//!    over the cluster representatives and rebuilt with the standard builder
//!    policy, which drops faces that collapsed below 3 corners, collapses
//!    repeated consecutive corners and repairs anything non-manifold the weld
//!    created.
//!
//! Corner layers follow their corners and face layers their faces, so UV
//! splits survive the weld as differing corner values. Marked seam and sharp
//! edge flags ([`Mesh::set_seam`], [`Mesh::set_sharp`]) are not carried: the
//! merged mesh has none (the Weld modifier, which shares this rebuild, does
//! carry them). If nothing merges, the mesh is
//! left untouched (handles stay valid); otherwise vertices, edges and faces
//! are renumbered and [`MergeResult::vertex_map`] translates vertex handles.

use super::util::collect;
use crate::attr::AttrLayers;
use crate::handles::{FaceId, VertId};
use crate::math::{Point3, Scalar};
use crate::mesh::{Mesh, DEAD, NONE};

/// What [`merge_by_distance`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MergeResult {
    /// For each old vertex slot, the vertex it became (`None` if it was
    /// deleted before the call). Several old vertices may share one.
    pub vertex_map: Vec<Option<VertId>>,
    /// For each old face slot, the face it became (`None` if it was deleted
    /// before the call or collapsed).
    pub face_map: Vec<Option<FaceId>>,
    /// Number of vertices removed by welding.
    pub merged_vertices: usize,
    /// Number of faces dropped because they collapsed.
    pub removed_faces: usize,
}

/// Welds vertices within `distance` of each other (see module docs).
pub fn merge_by_distance(mesh: &mut Mesh, distance: Scalar) -> MergeResult {
    merge_vertices_by_distance(mesh, distance, None)
}

/// Like [`merge_by_distance`], but only the given vertices (when `Some`) may
/// weld, and only with each other. Dead or repeated handles are ignored.
pub fn merge_vertices_by_distance(
    mesh: &mut Mesh,
    distance: Scalar,
    only: Option<&[VertId]>,
) -> MergeResult {
    let nv = mesh.v_he.len();
    let live: Vec<u32> = match only {
        None => (0..nv as u32)
            .filter(|&v| mesh.v_he[v as usize] != DEAD)
            .collect(),
        Some(vs) => {
            let mut l: Vec<u32> = vs
                .iter()
                .map(|v| v.raw())
                .filter(|&v| (v as usize) < nv && mesh.v_he[v as usize] != DEAD)
                .collect();
            l.sort_unstable();
            l.dedup();
            l
        }
    };
    let rep = clusters(&mesh.pos, &live, distance.max(0.0));
    match rebuild_welded(mesh, &live, &rep, false, false) {
        Ok((Some(out), res)) => {
            *mesh = out;
            res
        }
        Ok((None, res)) => res,
        // Only non-finite positions fail the rebuild: such a mesh is left
        // as it is.
        Err(_) => identity_merge(mesh),
    }
}

/// The result of a merge that merged nothing.
pub(crate) fn identity_merge(mesh: &Mesh) -> MergeResult {
    MergeResult {
        vertex_map: (0..mesh.v_he.len() as u32)
            .map(|v| (mesh.v_he[v as usize] != DEAD).then_some(VertId(v)))
            .collect(),
        face_map: (0..mesh.f_he.len() as u32)
            .map(|f| (mesh.f_he[f as usize] != DEAD).then_some(FaceId(f)))
            .collect(),
        merged_vertices: 0,
        removed_faces: 0,
    }
}

/// Collapses every cluster of `live` onto one vertex and rebuilds the
/// faces (see the module docs). `rep[i]` is the index into `live` of the
/// root of `live[i]`'s cluster, the cluster's lowest index; vertices outside
/// `live` stay as they are. The merged vertex sits at its root's position,
/// or with `centroid` at the mean of its cluster's positions (f64 sums in
/// slot order). Its vertex layers and skin weights are the root's. With
/// `carry_flags`, a marked seam or sharp edge stays marked when its two
/// merged ends still share an edge. Returns the new mesh, or `None` when
/// nothing merges (the input stands); fails (with the builder's error) only
/// on non-finite positions.
pub(crate) fn rebuild_welded(
    mesh: &Mesh,
    live: &[u32],
    rep: &[u32],
    centroid: bool,
    carry_flags: bool,
) -> Result<(Option<Mesh>, MergeResult), crate::mesh::BuildError> {
    let nv = mesh.v_he.len();
    let identity = identity_merge;
    // rep is indexed like `live`; rep[i] is the live index of the cluster root.
    let n_roots = rep
        .iter()
        .enumerate()
        .filter(|&(i, &r)| r as usize == i)
        .count();
    if n_roots == live.len() {
        return Ok((None, identity(mesh)));
    }

    // Cluster root slot per old vertex slot (vertices outside `live` are
    // their own root).
    let mut root_of: Vec<u32> = (0..nv as u32).collect();
    for i in 0..live.len() {
        root_of[live[i] as usize] = live[rep[i] as usize];
    }
    // New vertex numbering: roots in slot order.
    let mut new_id = vec![NONE; nv];
    let mut root_slot: Vec<u32> = Vec::with_capacity(nv);
    for v in 0..nv {
        if mesh.v_he[v] != DEAD && root_of[v] as usize == v {
            new_id[v] = root_slot.len() as u32;
            root_slot.push(v as u32);
        }
    }
    let mut vertex_map_raw = vec![NONE; nv];
    for v in 0..nv {
        if mesh.v_he[v] != DEAD {
            vertex_map_raw[v] = new_id[root_of[v] as usize];
        }
    }

    // Faces over representatives.
    let mut corners: Vec<u32> = Vec::with_capacity(mesh.he.len() / 2 + 8);
    let mut corner_he: Vec<u32> = Vec::with_capacity(corners.capacity());
    let mut offsets: Vec<u32> = Vec::with_capacity(mesh.f_he.len() + 1);
    let mut face_src: Vec<u32> = Vec::with_capacity(mesh.f_he.len());
    offsets.push(0);
    for f in 0..mesh.f_he.len() {
        let h0 = mesh.f_he[f];
        if h0 == DEAD {
            continue;
        }
        let mut h = h0;
        loop {
            corners.push(vertex_map_raw[mesh.he[h as usize].from as usize]);
            corner_he.push(h);
            h = mesh.he[h as usize].next;
            if h == h0 {
                break;
            }
        }
        offsets.push(corners.len() as u32);
        face_src.push(f as u32);
    }
    let positions: Vec<Point3> = if centroid {
        let mut acc = vec![([0.0f64; 3], 0u32); root_slot.len()];
        for v in 0..nv {
            let k = vertex_map_raw[v];
            if k != NONE {
                let (a, c) = &mut acc[k as usize];
                for (x, &p) in a.iter_mut().zip(&mesh.pos[v]) {
                    *x += p as f64;
                }
                *c += 1;
            }
        }
        acc.iter()
            .map(|(a, c)| a.map(|x| (x / *c as f64) as Scalar))
            .collect()
    } else {
        root_slot.iter().map(|&v| mesh.pos[v as usize]).collect()
    };
    let (mut out, report) = Mesh::from_flat_polygons(&positions, &corners, &offsets)?;
    if carry_flags && (mesh.has_seams() || mesh.has_sharp()) {
        carry_edge_flags(mesh, &vertex_map_raw, &report.vertex_origin, &mut out);
    }

    // Attributes through the build report.
    let vsrc: Vec<u32> = report
        .vertex_origin
        .iter()
        .map(|&i| root_slot[i as usize])
        .collect();
    let csrc: Vec<u32> = report
        .corner_origin
        .iter()
        .map(|&c| {
            if c == NONE {
                NONE
            } else {
                corner_he[c as usize]
            }
        })
        .collect();
    let fsrc: Vec<u32> = report
        .face_origin
        .iter()
        .map(|&i| face_src[i as usize])
        .collect();
    let gather = |l: &AttrLayers, src: &[u32]| AttrLayers {
        layers: l
            .layers
            .iter()
            .map(|(n, d)| (n.clone(), d.gather(src)))
            .collect(),
    };
    out.vattrs = gather(&mesh.vattrs, &vsrc);
    out.cattrs = gather(&mesh.cattrs, &csrc);
    out.fattrs = gather(&mesh.fattrs, &fsrc);
    out.weights = mesh.weights.as_ref().map(|w| w.gather(&vsrc));

    // Old slot -> new vertex. Builder copies (fan splits) keep the first one.
    let mut first_copy = vec![NONE; root_slot.len()];
    for (nvx, &o) in report.vertex_origin.iter().enumerate() {
        if first_copy[o as usize] == NONE {
            first_copy[o as usize] = nvx as u32;
        }
    }
    let vertex_map = vertex_map_raw
        .iter()
        .map(|&r| (r != NONE).then(|| VertId(first_copy[r as usize])))
        .collect();
    let mut face_map = vec![None; mesh.f_he.len()];
    for (nf, &i) in report.face_origin.iter().enumerate() {
        face_map[face_src[i as usize] as usize] = Some(FaceId(nf as u32));
    }
    let res = MergeResult {
        vertex_map,
        face_map,
        merged_vertices: live.len() - n_roots,
        removed_faces: report.dropped_faces.len(),
    };
    Ok((Some(out), res))
}

/// Marks the edges of `out` whose ends (through `origin`, an output vertex's
/// merged vertex) were joined by a marked seam or sharp edge of `mesh`
/// (ends through `merged`, an old slot's merged vertex). An edge that
/// collapsed to a point leaves nothing.
pub(crate) fn carry_edge_flags(mesh: &Mesh, merged: &[u32], origin: &[u32], out: &mut Mesh) {
    let key = |a: u32, b: u32| if a < b { (a, b) } else { (b, a) };
    let mut seams: Vec<(u32, u32)> = Vec::new();
    let mut sharp: Vec<(u32, u32)> = Vec::new();
    for e in mesh.edges() {
        let (s, h) = (mesh.is_seam(e), mesh.is_sharp(e));
        if !s && !h {
            continue;
        }
        let (a, b) = mesh.edge_vertices(e);
        let (a, b) = (merged[a.index()], merged[b.index()]);
        if a == b || a == NONE || b == NONE {
            continue;
        }
        if s {
            seams.push(key(a, b));
        }
        if h {
            sharp.push(key(a, b));
        }
    }
    seams.sort_unstable();
    sharp.sort_unstable();
    let edges: Vec<_> = out.edges().collect();
    for e in edges {
        let (a, b) = out.edge_vertices(e);
        let k = key(origin[a.index()], origin[b.index()]);
        if seams.binary_search(&k).is_ok() {
            out.set_seam_raw(e.index(), true);
        }
        if sharp.binary_search(&k).is_ok() {
            out.set_sharp_raw(e.index(), true);
        }
    }
}

/// Union-find root per live vertex (as an index into `live`); roots are the
/// lowest index of their cluster.
pub(crate) fn clusters(pos: &[Point3], live: &[u32], d: Scalar) -> Vec<u32> {
    let n = live.len();
    let mut parent: Vec<u32> = (0..n as u32).collect();
    if n < 2 {
        return parent;
    }
    fn find(parent: &mut [u32], mut x: u32) -> u32 {
        while parent[x as usize] != x {
            let g = parent[parent[x as usize] as usize];
            parent[x as usize] = g;
            x = g;
        }
        x
    }
    close_pairs(pos, live, d, false, |a, b| {
        let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
        if ra != rb {
            let (lo, hi) = if ra < rb { (ra, rb) } else { (rb, ra) };
            parent[hi as usize] = lo;
        }
    });
    for i in 0..n as u32 {
        let r = find(&mut parent, i);
        parent[i as usize] = r;
    }
    parent
}

/// The live vertices binned into a uniform grid of cells of side at least
/// `2 * d` (grown if the bounding box would need more than 2^20 cells per
/// axis), so every pair within `d` lies in the same or neighbouring cells.
/// Cell keys are linear with a one-cell border, so a neighbour's key is the
/// cell's key plus `(dx * dim[1] + dy) * dim[2] + dz`.
pub(crate) struct Cells {
    /// `(cell key, index into live)`, sorted by key.
    pub(crate) keys: Vec<(u64, u32)>,
    /// The distinct cell keys, ascending.
    pub(crate) cell_key: Vec<u64>,
    /// Start of each cell's run in `keys`, plus the end.
    pub(crate) cell_start: Vec<u32>,
    /// Cells per axis, borders included.
    pub(crate) dim: [u64; 3],
    lo: [Scalar; 3],
    inv: Scalar,
}

impl Cells {
    pub(crate) fn new(pos: &[Point3], live: &[u32], d: Scalar) -> Cells {
        let n = live.len();
        let p = |i: usize| pos[live[i] as usize];
        let mut lo = [Scalar::INFINITY; 3];
        let mut hi = [Scalar::NEG_INFINITY; 3];
        for i in 0..n {
            let q = p(i);
            for k in 0..3 {
                lo[k] = lo[k].min(q[k]);
                hi[k] = hi[k].max(q[k]);
            }
        }
        let ext = (0..3).map(|k| hi[k] - lo[k]).fold(0.0, Scalar::max);
        let mut cell = (2.0 * d).max(ext / (1u32 << 20) as Scalar);
        if cell.is_nan() || cell <= 0.0 || cell.is_infinite() {
            cell = Scalar::MIN_POSITIVE.max(ext); // d == 0 and a single point / flat
            if cell.is_nan() || cell <= 0.0 {
                cell = 1.0;
            }
        }
        let inv = 1.0 / cell;
        let dim: [u64; 3] = std::array::from_fn(|k| (((hi[k] - lo[k]) * inv) as u64) + 3);
        let mut g = Cells {
            keys: Vec::new(),
            cell_key: Vec::new(),
            cell_start: Vec::new(),
            dim,
            lo,
            inv,
        };
        let mut keys: Vec<(u64, u32)> = collect(n, |i| (g.key_of(p(i)), i as u32));
        radix_sort(&mut keys, dim[0] * dim[1] * dim[2]);
        for (i, &(k, _)) in keys.iter().enumerate() {
            if g.cell_key.last() != Some(&k) {
                g.cell_key.push(k);
                g.cell_start.push(i as u32);
            }
        }
        g.cell_start.push(n as u32);
        g.keys = keys;
        g
    }

    /// The key of the cell holding `q`.
    pub(crate) fn key_of(&self, q: Point3) -> u64 {
        let (lo, inv, dim) = (self.lo, self.inv, self.dim);
        let c: [u64; 3] =
            std::array::from_fn(|k| (((q[k] - lo[k]) * inv) as u64).min(dim[k] - 3) + 1);
        (c[0] * dim[1] + c[1]) * dim[2] + c[2]
    }
}

/// Calls `pair(a, b)` (indices into `live`) once for every pair of live
/// vertices at most `d` apart (`strict`: less than `d` apart), each pair
/// once, in an order that depends only on the positions.
pub(crate) fn close_pairs(
    pos: &[Point3],
    live: &[u32],
    d: Scalar,
    strict: bool,
    mut pair: impl FnMut(u32, u32),
) {
    let n = live.len();
    if n < 2 {
        return;
    }
    let p = |i: usize| pos[live[i] as usize];
    let Cells {
        keys,
        cell_key,
        cell_start,
        dim,
        ..
    } = Cells::new(pos, live, d);
    let nc = cell_key.len();

    let d2 = d * d;
    let close = |a: u32, b: u32| {
        let (x, y) = (p(a as usize), p(b as usize));
        let dx = x[0] - y[0];
        let dy = x[1] - y[1];
        let dz = x[2] - y[2];
        let q = dx * dx + dy * dy + dz * dz;
        if strict {
            q < d2
        } else {
            q <= d2
        }
    };

    // Within each cell.
    for c in 0..nc {
        let (s, e) = (cell_start[c] as usize, cell_start[c + 1] as usize);
        for i in s..e {
            for j in i + 1..e {
                let (a, b) = (keys[i].1, keys[j].1);
                if close(a, b) {
                    pair(a, b);
                }
            }
        }
    }
    // Forward neighbours: offsets (dx, dy, dz) > (0, 0, 0) lexicographically.
    // For each (dx, dy) the dz offsets are consecutive keys, so one sorted
    // walk covers them (5 walks for the 13 offsets). Roots are the lowest
    // index of each cluster whatever order the pairs are joined in.
    let (d1, d2s) = (dim[1] as i64, dim[2] as i64);
    let mut groups: Vec<(u64, u64)> = Vec::with_capacity(5);
    for dx in -1i64..=1 {
        for dy in -1i64..=1 {
            let dzs: Vec<i64> = (-1i64..=1).filter(|&dz| (dx, dy, dz) > (0, 0, 0)).collect();
            if let (Some(&lo), Some(&hi)) = (dzs.first(), dzs.last()) {
                let base = (dx * d1 + dy) * d2s;
                groups.push(((base + lo) as u64, (base + hi) as u64));
            }
        }
    }
    for &(lo_off, hi_off) in &groups {
        let mut j = 0usize;
        for c in 0..nc {
            let (lo, hi) = (cell_key[c] + lo_off, cell_key[c] + hi_off);
            while j < nc && cell_key[j] < lo {
                j += 1;
            }
            if j == nc {
                break;
            }
            let (s, e) = (cell_start[c] as usize, cell_start[c + 1] as usize);
            let mut jj = j;
            while jj < nc && cell_key[jj] <= hi {
                let (s2, e2) = (cell_start[jj] as usize, cell_start[jj + 1] as usize);
                for a in s..e {
                    for b in s2..e2 {
                        let (x, y) = (keys[a].1, keys[b].1);
                        if close(x, y) {
                            pair(x, y);
                        }
                    }
                }
                jj += 1;
            }
        }
    }
}

/// LSD radix sort of `(key, payload)` by key, keys `< bound`.
fn radix_sort(v: &mut Vec<(u64, u32)>, bound: u64) {
    let bits = 64 - bound.leading_zeros();
    if v.len() < 256 {
        v.sort_unstable_by_key(|x| x.0);
        return;
    }
    const R: u32 = 11;
    let mut tmp: Vec<(u64, u32)> = vec![(0, 0); v.len()];
    let mut shift = 0;
    let mut src_is_v = true;
    while shift < bits {
        let (src, dst) = if src_is_v {
            (&v[..], &mut tmp[..])
        } else {
            (&tmp[..], &mut v[..])
        };
        let mut count = [0usize; 1 << R];
        for x in src {
            count[((x.0 >> shift) & ((1 << R) - 1)) as usize] += 1;
        }
        let mut sum = 0;
        for c in count.iter_mut() {
            let t = *c;
            *c = sum;
            sum += t;
        }
        for x in src {
            let b = ((x.0 >> shift) & ((1 << R) - 1)) as usize;
            dst[count[b]] = *x;
            count[b] += 1;
        }
        src_is_v = !src_is_v;
        shift += R;
    }
    if !src_is_v {
        std::mem::swap(v, &mut tmp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attr::{AttrDomain, UV0};
    use crate::FaceId;

    fn split_grid(n: u32) -> Mesh {
        let g = Mesh::grid(n, n, 2.0, 2.0);
        let mut p = Vec::new();
        let mut f = Vec::new();
        for face in g.faces() {
            let base = p.len() as u32;
            for v in g.face_vertices(face) {
                p.push(g.position(v));
            }
            f.push([base, base + 1, base + 2, base + 3]);
        }
        Mesh::from_polygons(&p, &f).unwrap()
    }

    #[test]
    fn split_grid_welds_back() {
        let n = 16;
        let mut m = split_grid(n);
        assert_eq!(m.num_vertices(), (4 * n * n) as usize);
        let r = merge_by_distance(&mut m, 1e-4);
        m.validate().unwrap();
        let w = (n + 1) as usize;
        assert_eq!(m.num_vertices(), w * w);
        assert_eq!(m.num_edges(), 2 * n as usize * w);
        assert_eq!(m.num_faces(), (n * n) as usize);
        assert_eq!(r.merged_vertices, (4 * n * n) as usize - w * w);
        assert_eq!(m.euler_characteristic(), 1);
    }

    #[test]
    fn subset_only_welds_listed_vertices() {
        let mut m = split_grid(2);
        // Only the 4 vertices of face 0 and face 1 near their shared edge.
        let only: Vec<VertId> = [1u32, 2, 4, 7].iter().map(|&v| VertId(v)).collect();
        let r = merge_vertices_by_distance(&mut m, 1e-4, Some(&only));
        m.validate().unwrap();
        assert_eq!(r.merged_vertices, 2);
        assert_eq!(m.num_vertices(), 16 - 2);
        assert!(r.face_map.iter().all(|f| f.is_some()));
    }

    #[test]
    fn nothing_to_merge_keeps_handles() {
        let mut m = Mesh::grid(4, 4, 1.0, 1.0);
        let before = m.clone();
        let r = merge_by_distance(&mut m, 1e-3);
        assert_eq!(m, before);
        assert_eq!(r.merged_vertices, 0);
    }

    #[test]
    fn collapsing_faces_are_removed_and_uvs_kept() {
        // A thin quad whose two short sides collapse makes it degenerate.
        let p = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1e-5, 0.0],
            [0.0, 1e-5, 0.0],
            [2.0, 0.0, 0.0],
            [2.0, 1.0, 0.0],
        ];
        let mut m = Mesh::from_polygons(&p, &[vec![0u32, 1, 2, 3], vec![1, 4, 5, 2]]).unwrap();
        m.add_attr(AttrDomain::Corner, UV0, crate::attr::AttrKind::Vec2);
        let r = merge_by_distance(&mut m, 1e-3);
        m.validate().unwrap();
        assert_eq!(r.removed_faces, 1);
        assert_eq!(m.num_faces(), 1);
        // Roots 0, 1, 4, 5; vertex 0 is left isolated, the triangle 1-4-5 remains.
        assert_eq!(m.num_vertices(), 4);
        assert_eq!(m.face_degree(FaceId(0)), 3);
        assert!(m.attr(AttrDomain::Corner, UV0).is_some());
        assert_eq!(r.vertex_map[2], r.vertex_map[1]);
    }

    #[test]
    fn chains_merge_transitively_and_radix_sorts() {
        let pts: Vec<Point3> = (0..10).map(|i| [i as f32 * 0.9e-3, 0.0, 0.0]).collect();
        let live: Vec<u32> = (0..10).collect();
        let r = clusters(&pts, &live, 1e-3);
        assert!(r.iter().all(|&x| x == 0));
        let mut v: Vec<(u64, u32)> = (0..5000u32)
            .map(|i| (((i * 7919) % 5003) as u64, i))
            .collect();
        radix_sort(&mut v, 5003);
        assert!(v.windows(2).all(|w| w[0].0 <= w[1].0));
    }
}
