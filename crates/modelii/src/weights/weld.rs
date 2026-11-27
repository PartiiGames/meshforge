//! Welding coincident vertices and finding connected shells (design §3.1).
//!
//! Inputs from glTF are split at every UV and normal seam, so the same surface
//! point appears as several vertices. Solving on that soup would tear the
//! weights apart at seams. [`weld`] merges vertices closer than a tolerance,
//! keeps a map back to the input, and drops triangles that collapse.
//! [`Shells`] then labels the connected components of the welded mesh.

use super::TriMeshRef;
use crate::hash::FxHashMap;
use crate::math::{cross, length, sub, Aabb, Point3};

/// Marks an input vertex that no surviving triangle uses.
pub const UNMAPPED: u32 = u32::MAX;

/// Result of [`weld`].
#[derive(Clone, Debug, Default)]
pub struct Weld {
    /// Welded vertex positions (each is the position of its first input vertex).
    pub positions: Vec<Point3>,
    /// Input vertex to welded vertex, [`UNMAPPED`] for input vertices that no
    /// surviving triangle uses (unreferenced, or only in collapsed triangles).
    pub vert_map: Vec<u32>,
    /// Welded vertex to the first input vertex that maps to it.
    pub vert_src: Vec<u32>,
    /// Welded triangles. None repeats a vertex.
    pub tris: Vec<[u32; 3]>,
    /// Welded triangle to input triangle.
    pub tri_src: Vec<u32>,
    /// Input triangles dropped because two or more corners welded together.
    pub dropped_triangles: usize,
    /// Absolute weld distance used.
    pub epsilon: f32,
}

impl Weld {
    /// Number of welded vertices.
    pub fn num_vertices(&self) -> usize {
        self.positions.len()
    }

    /// Copies per-welded-vertex values back to the input vertices. Input
    /// vertices that are [`UNMAPPED`] get `fill`.
    pub fn scatter<T: Clone>(&self, welded: &[T], fill: T) -> Vec<T> {
        self.vert_map
            .iter()
            .map(|&w| {
                if w == UNMAPPED {
                    fill.clone()
                } else {
                    welded[w as usize].clone()
                }
            })
            .collect()
    }
}

/// Welds vertices closer than `eps_rel` times the bounding-box diagonal
/// (design default `1e-5`). `eps_rel <= 0` welds only bitwise-equal positions.
///
/// Greedy and deterministic: input vertices are visited in order, and each
/// joins the first earlier representative within the tolerance, else becomes
/// a representative itself. Triangles whose corners weld together are dropped.
/// Indices are assumed valid ([`TriMeshRef::validate`]); out-of-range triangles
/// are dropped.
pub fn weld(mesh: &TriMeshRef, eps_rel: f32) -> Weld {
    let pos = mesh.positions;
    let nv = pos.len();
    let diag = Aabb::from_points(pos.iter().copied())
        .map(|b| length(b.size()))
        .unwrap_or(0.0);
    let eps = if eps_rel > 0.0 && diag > 0.0 && diag.is_finite() {
        eps_rel * diag
    } else {
        0.0
    };

    // Which input vertices are referenced at all.
    let mut used = vec![false; nv];
    for &i in mesh.indices {
        if (i as usize) < nv {
            used[i as usize] = true;
        }
    }

    // Spatial hash: cells of size 2·eps, so the eps-box around a point touches
    // at most 2 cells per axis. `head` maps a cell to its first representative;
    // `next` chains representatives in the same cell.
    let cell = if eps > 0.0 { 2.0 * eps } else { 1.0 };
    let inv = 1.0 / cell as f64;
    let key = |c: [i64; 3]| -> u64 {
        (c[0] as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ (c[1] as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
            ^ (c[2] as u64).wrapping_mul(0x1656_67B1_9E37_79F9)
    };
    let mut head: FxHashMap<u64, u32> = FxHashMap::default();
    head.reserve(nv);
    let mut next: Vec<u32> = Vec::with_capacity(nv);
    let mut rep_pos: Vec<Point3> = Vec::with_capacity(nv);
    let mut rep_src: Vec<u32> = Vec::with_capacity(nv);
    let mut first_map = vec![UNMAPPED; nv];
    let eps2 = eps * eps;

    for v in 0..nv {
        if !used[v] {
            continue;
        }
        let p = pos[v];
        let mut found = UNMAPPED;
        if eps > 0.0 {
            let lo = p.map(|x| ((x - eps) as f64 * inv).floor() as i64);
            let hi = p.map(|x| ((x + eps) as f64 * inv).floor() as i64);
            for cx in lo[0]..=hi[0] {
                for cy in lo[1]..=hi[1] {
                    for cz in lo[2]..=hi[2] {
                        let mut r = head.get(&key([cx, cy, cz])).copied().unwrap_or(UNMAPPED);
                        while r != UNMAPPED {
                            let d = sub(rep_pos[r as usize], p);
                            if d[0] * d[0] + d[1] * d[1] + d[2] * d[2] <= eps2
                                && (found == UNMAPPED || r < found)
                            {
                                found = r;
                            }
                            r = next[r as usize];
                        }
                    }
                }
            }
        } else {
            let c = p.map(|x| x.to_bits() as i64);
            let mut r = head.get(&key(c)).copied().unwrap_or(UNMAPPED);
            while r != UNMAPPED {
                if rep_pos[r as usize].map(f32::to_bits) == p.map(f32::to_bits) {
                    found = r;
                    break;
                }
                r = next[r as usize];
            }
        }
        if found == UNMAPPED {
            found = rep_pos.len() as u32;
            let c = if eps > 0.0 {
                p.map(|x| (x as f64 * inv).floor() as i64)
            } else {
                p.map(|x| x.to_bits() as i64)
            };
            let slot = head.entry(key(c)).or_insert(UNMAPPED);
            next.push(*slot);
            *slot = found;
            rep_pos.push(p);
            rep_src.push(v as u32);
        }
        first_map[v] = found;
    }

    // Weld triangles, drop collapsed ones.
    let nt = mesh.indices.len() / 3;
    let mut tris = Vec::with_capacity(nt);
    let mut tri_src = Vec::with_capacity(nt);
    let mut dropped = 0;
    for t in 0..nt {
        let c = &mesh.indices[3 * t..3 * t + 3];
        if c.iter().any(|&i| i as usize >= nv) {
            dropped += 1;
            continue;
        }
        let w = [0, 1, 2].map(|k| first_map[c[k] as usize]);
        if w[0] == w[1] || w[1] == w[2] || w[0] == w[2] {
            dropped += 1;
            continue;
        }
        tris.push(w);
        tri_src.push(t as u32);
    }

    // Compact away representatives that no surviving triangle uses, keeping order.
    let mut alive = vec![UNMAPPED; rep_pos.len()];
    for t in &tris {
        for &w in t {
            alive[w as usize] = 0;
        }
    }
    let mut positions = Vec::with_capacity(rep_pos.len());
    let mut vert_src = Vec::with_capacity(rep_pos.len());
    for r in 0..rep_pos.len() {
        if alive[r] == 0 {
            alive[r] = positions.len() as u32;
            positions.push(rep_pos[r]);
            vert_src.push(rep_src[r]);
        }
    }
    for t in &mut tris {
        for w in t.iter_mut() {
            *w = alive[*w as usize];
        }
    }
    let vert_map = first_map
        .iter()
        .map(|&r| {
            if r == UNMAPPED {
                UNMAPPED
            } else {
                alive[r as usize]
            }
        })
        .collect();

    Weld {
        positions,
        vert_map,
        vert_src,
        tris,
        tri_src,
        dropped_triangles: dropped,
        epsilon: eps,
    }
}

/// Connected components ("shells") of a triangle mesh.
#[derive(Clone, Debug, Default)]
pub struct Shells {
    /// Shell of each vertex (`u32::MAX` for vertices no triangle uses).
    pub vert_shell: Vec<u32>,
    /// Shell of each triangle.
    pub tri_shell: Vec<u32>,
    /// CSR offsets into `tris`: shell `s` owns `tris[offsets[s]..offsets[s + 1]]`.
    pub offsets: Vec<u32>,
    /// Triangle indices grouped by shell, ascending within each shell.
    pub tris: Vec<u32>,
    /// Surface area of each shell.
    pub area: Vec<f64>,
    /// Vertex count of each shell.
    pub vertex_count: Vec<u32>,
}

impl Shells {
    /// Labels the connected components of `tris` over `num_vertices` vertices.
    /// Shells are numbered in order of their first triangle.
    pub fn new(positions: &[Point3], tris: &[[u32; 3]]) -> Shells {
        let nv = positions.len();
        let mut parent: Vec<u32> = (0..nv as u32).collect();
        fn find(p: &mut [u32], mut x: u32) -> u32 {
            while p[x as usize] != x {
                let g = p[p[x as usize] as usize];
                p[x as usize] = g;
                x = g;
            }
            x
        }
        for t in tris {
            for &v in &t[1..] {
                let a = find(&mut parent, t[0]);
                let b = find(&mut parent, v);
                if a != b {
                    // Union towards the smaller index keeps it deterministic.
                    let (lo, hi) = if a < b { (a, b) } else { (b, a) };
                    parent[hi as usize] = lo;
                }
            }
        }
        let mut root_shell = vec![u32::MAX; nv];
        let mut tri_shell = Vec::with_capacity(tris.len());
        let mut count = 0u32;
        let mut area = Vec::new();
        for t in tris {
            let r = find(&mut parent, t[0]) as usize;
            if root_shell[r] == u32::MAX {
                root_shell[r] = count;
                count += 1;
                area.push(0.0);
            }
            let s = root_shell[r];
            tri_shell.push(s);
            let p = t.map(|i| positions[i as usize]);
            area[s as usize] += 0.5 * length(cross(sub(p[1], p[0]), sub(p[2], p[0]))) as f64;
        }
        let mut vert_shell = vec![u32::MAX; nv];
        let mut vertex_count = vec![0u32; count as usize];
        for t in tris {
            let s = root_shell[find(&mut parent, t[0]) as usize];
            for &v in t {
                if vert_shell[v as usize] == u32::MAX {
                    vert_shell[v as usize] = s;
                    vertex_count[s as usize] += 1;
                }
            }
        }
        let mut offsets = vec![0u32; count as usize + 1];
        for &s in &tri_shell {
            offsets[s as usize + 1] += 1;
        }
        for s in 0..count as usize {
            offsets[s + 1] += offsets[s];
        }
        let mut fill = offsets.clone();
        let mut grouped = vec![0u32; tris.len()];
        for (t, &s) in tri_shell.iter().enumerate() {
            grouped[fill[s as usize] as usize] = t as u32;
            fill[s as usize] += 1;
        }
        Shells {
            vert_shell,
            tri_shell,
            offsets,
            tris: grouped,
            area,
            vertex_count,
        }
    }

    /// Number of shells.
    pub fn count(&self) -> usize {
        self.area.len()
    }

    /// Triangle indices of shell `s`.
    pub fn shell_tris(&self, s: usize) -> &[u32] {
        &self.tris[self.offsets[s] as usize..self.offsets[s + 1] as usize]
    }

    /// Shell with the largest area (`None` if there are no triangles).
    pub fn largest(&self) -> Option<usize> {
        (0..self.count()).max_by(|&a, &b| self.area[a].total_cmp(&self.area[b]).then(b.cmp(&a)))
    }
}

/// A shell copied out with local vertex numbering.
#[derive(Clone, Debug, Default)]
pub struct SubMesh {
    /// Local vertex positions.
    pub positions: Vec<Point3>,
    /// Local triangles.
    pub tris: Vec<[u32; 3]>,
    /// Local vertex to the vertex of the mesh it was cut from.
    pub vert_of: Vec<u32>,
}

/// Copies the triangles `tri_ids` of `(positions, tris)` into a [`SubMesh`].
/// Local vertices are numbered in order of first use.
pub fn extract(positions: &[Point3], tris: &[[u32; 3]], tri_ids: &[u32]) -> SubMesh {
    let mut local = vec![u32::MAX; positions.len()];
    let mut out = SubMesh::default();
    for &t in tri_ids {
        let tri = tris[t as usize].map(|v| {
            if local[v as usize] == u32::MAX {
                local[v as usize] = out.positions.len() as u32;
                out.positions.push(positions[v as usize]);
                out.vert_of.push(v);
            }
            local[v as usize]
        });
        out.tris.push(tri);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Mesh;

    #[test]
    fn welds_seams_and_maps_back() {
        // A cube split at every corner (24 vertices, as glTF would give).
        let cube = Mesh::cube(2.0).to_tri_mesh();
        let mut pos = Vec::new();
        let mut idx = Vec::new();
        for t in cube.indices.chunks_exact(3) {
            for &i in t {
                idx.push(pos.len() as u32);
                pos.push(cube.positions[i as usize]);
            }
        }
        // Nudge one copy by less than eps.
        pos[5][0] += 1e-7;
        let w = weld(&TriMeshRef::new(&pos, &idx), 1e-5);
        assert_eq!(w.num_vertices(), 8);
        assert_eq!(w.tris.len(), 12);
        assert_eq!(w.dropped_triangles, 0);
        for (i, &m) in w.vert_map.iter().enumerate() {
            let d = sub(w.positions[m as usize], pos[i]);
            assert!(length(d) <= w.epsilon);
        }
        let back = w.scatter(&(0..8u32).collect::<Vec<_>>(), u32::MAX);
        assert_eq!(back.len(), pos.len());
        let s = Shells::new(&w.positions, &w.tris);
        assert_eq!(s.count(), 1);
        assert!((s.area[0] - 24.0).abs() < 1e-4);
    }

    #[test]
    fn drops_collapsed_and_finds_shells() {
        let pos = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [5.0, 0.0, 0.0],
            [6.0, 0.0, 0.0],
            [5.0, 1.0, 0.0],
            [5.0, 1.0, 0.0], // duplicate of 5
            [9.0, 9.0, 9.0], // unreferenced
        ];
        let idx = [0, 1, 2, 3, 4, 5, 3, 5, 6, 0, 0, 1];
        let w = weld(&TriMeshRef::new(&pos, &idx), 1e-5);
        assert_eq!(w.tris.len(), 2);
        assert_eq!(w.dropped_triangles, 2);
        assert_eq!(w.num_vertices(), 6);
        assert_eq!(w.vert_map[7], UNMAPPED);
        assert_eq!(w.vert_map[5], w.vert_map[6]);
        let s = Shells::new(&w.positions, &w.tris);
        assert_eq!(s.count(), 2);
        assert_eq!(s.shell_tris(1), &[1]);
        let sub = extract(&w.positions, &w.tris, s.shell_tris(1));
        assert_eq!(sub.positions.len(), 3);
        assert_eq!(sub.tris, vec![[0, 1, 2]]);
    }

    #[test]
    fn exact_weld_when_eps_zero() {
        let pos = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [1e-9, 0.0, 0.0],
        ];
        let idx = [0, 1, 2, 3, 1, 2];
        let w = weld(&TriMeshRef::new(&pos, &idx), 0.0);
        assert_eq!(w.num_vertices(), 4);
        let w = weld(&TriMeshRef::new(&pos, &idx), 1e-5);
        assert_eq!(w.num_vertices(), 3);
        assert_eq!(w.tris.len(), 2); // duplicate triangle is kept
    }
}
