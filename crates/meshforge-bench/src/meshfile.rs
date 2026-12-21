//! The result-mesh file of the bench-blender quality check (`.mfbq`).
//!
//! Both sides of a timed benchmark write the mesh their op produced, untimed,
//! in this format: `blender_bench.py` (`write_meshfile`) and `meshforge-bench`
//! (`--mesh-out`). `bench-quality` reads both. Little-endian:
//!
//! ```text
//! magic  b"MFBQ"
//! u32    version (1)
//! u32    V, F, C          vertices, faces, face corners
//! u32    flags            1 = vertex normals, 2 = corner UVs,
//!                         4 = no positions (V = 0; the corners index the case input),
//!                         8 = corner normals
//! f32    positions [V][3]
//! u32    face sizes [F]
//! u32    corners [C]      vertex index per corner, face 0's corners first
//! f32    normals [V][3]   if flags & 1
//! f32    uvs [C][2]       if flags & 2; glTF convention (v down)
//! f32    normals [C][3]   if flags & 8: per corner, in corner order
//! ```
//!
//! Flag 4 is used for the UV cases: they do not change the geometry, so only
//! the topology (to check it is the input's) and the UVs are written. The
//! CC0 body (`uv_project_body`) is therefore never written to a file here.

use meshforge::attr::{AttrDomain, AttrKind};
use meshforge::{Mesh, Point3, Vec3};
use std::io::{Read, Write};
use std::path::Path;

const MAGIC: &[u8; 4] = b"MFBQ";
const VERSION: u32 = 1;
/// Flag: vertex normals follow the corners.
pub const F_NORMALS: u32 = 1;
/// Flag: corner UVs follow.
pub const F_UVS: u32 = 2;
/// Flag: no positions; the corners index the case input's vertices.
pub const F_NO_POSITIONS: u32 = 4;
/// Flag: corner normals follow (after the UVs).
pub const F_CORNER_NORMALS: u32 = 8;

/// One result mesh as polygons.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MeshFile {
    /// Vertex positions (empty with [`F_NO_POSITIONS`]).
    pub pos: Vec<Point3>,
    /// Corner count of each face.
    pub sizes: Vec<u32>,
    /// Vertex index of each corner, face by face.
    pub corners: Vec<u32>,
    /// Per-vertex normals, if written.
    pub normals: Option<Vec<Vec3>>,
    /// Per-corner UVs (v down), if written.
    pub uvs: Option<Vec<[f32; 2]>>,
    /// True if the file carries no positions.
    pub no_positions: bool,
    /// Per-corner normals, if written.
    pub corner_normals: Option<Vec<Vec3>>,
}

fn rd_u32(r: &mut impl Read) -> std::io::Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn rd_f32s(r: &mut impl Read, n: usize) -> std::io::Result<Vec<f32>> {
    let mut b = vec![0u8; n * 4];
    r.read_exact(&mut b)?;
    Ok(b.chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect())
}

fn rd_u32s(r: &mut impl Read, n: usize) -> std::io::Result<Vec<u32>> {
    let mut b = vec![0u8; n * 4];
    r.read_exact(&mut b)?;
    Ok(b.chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect())
}

fn bad(msg: String) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, msg)
}

impl MeshFile {
    /// Polygons of the live faces of `m`, with vertices renumbered densely
    /// in slot order. `normals` is indexed by vertex slot; the UVs come from
    /// the corner layer `uv_layer` if given and present.
    pub fn from_mesh(m: &Mesh, normals: Option<&[Vec3]>, uv_layer: Option<&str>) -> MeshFile {
        let mut map = vec![u32::MAX; m.vertex_slots()];
        let mut out = MeshFile::default();
        let mut nrm = normals.map(|_| Vec::with_capacity(m.num_vertices()));
        for v in m.vertices() {
            map[v.index()] = out.pos.len() as u32;
            out.pos.push(m.position(v));
            if let (Some(o), Some(n)) = (nrm.as_mut(), normals) {
                o.push(n[v.index()]);
            }
        }
        out.normals = nrm;
        let uv = uv_layer
            .and_then(|l| m.attr(AttrDomain::Corner, l))
            .and_then(|a| a.as_vec2());
        let mut uvs = uv.map(|_| Vec::new());
        for f in m.faces() {
            let mut k = 0;
            for h in m.face_halfedges(f) {
                out.corners.push(map[m.from_vertex(h).index()]);
                if let (Some(o), Some(uv)) = (uvs.as_mut(), uv) {
                    o.push(uv[h.index()]);
                }
                k += 1;
            }
            out.sizes.push(k);
        }
        out.uvs = uvs;
        out
    }

    /// Adds the corner layer `layer` (`Vec3`, e.g. `normal`) of `m` as corner
    /// normals, in the order [`MeshFile::from_mesh`] wrote the corners.
    pub fn with_corner_normals(mut self, m: &Mesh, layer: &str) -> MeshFile {
        if let Some(n) = m.attr(AttrDomain::Corner, layer).and_then(|a| a.as_vec3()) {
            self.corner_normals = Some(
                m.faces()
                    .flat_map(|f| m.face_halfedges(f))
                    .map(|h| n[h.index()])
                    .collect(),
            );
        }
        self
    }

    /// Drops the positions and normals (see [`F_NO_POSITIONS`]).
    pub fn without_positions(mut self) -> MeshFile {
        self.pos.clear();
        self.normals = None;
        self.no_positions = true;
        self
    }

    /// Writes the file.
    pub fn write(&self, path: &Path) -> std::io::Result<()> {
        let mut flags = 0;
        if self.normals.is_some() {
            flags |= F_NORMALS;
        }
        if self.uvs.is_some() {
            flags |= F_UVS;
        }
        if self.no_positions {
            flags |= F_NO_POSITIONS;
        }
        if self.corner_normals.is_some() {
            flags |= F_CORNER_NORMALS;
        }
        let mut b: Vec<u8> = Vec::with_capacity(
            24 + self.pos.len() * 24 + self.sizes.len() * 4 + self.corners.len() * 12,
        );
        b.extend_from_slice(MAGIC);
        for x in [
            VERSION,
            self.pos.len() as u32,
            self.sizes.len() as u32,
            self.corners.len() as u32,
            flags,
        ] {
            b.extend_from_slice(&x.to_le_bytes());
        }
        for p in &self.pos {
            for x in p {
                b.extend_from_slice(&x.to_le_bytes());
            }
        }
        for x in self.sizes.iter().chain(&self.corners) {
            b.extend_from_slice(&x.to_le_bytes());
        }
        for n in self.normals.iter().flatten() {
            for x in n {
                b.extend_from_slice(&x.to_le_bytes());
            }
        }
        for t in self.uvs.iter().flatten() {
            for x in t {
                b.extend_from_slice(&x.to_le_bytes());
            }
        }
        for n in self.corner_normals.iter().flatten() {
            for x in n {
                b.extend_from_slice(&x.to_le_bytes());
            }
        }
        let mut f = std::fs::File::create(path)?;
        f.write_all(&b)
    }

    /// Reads a file written by either side.
    pub fn read(path: &Path) -> std::io::Result<MeshFile> {
        let bytes = std::fs::read(path)?;
        let mut r = bytes.as_slice();
        let mut magic = [0u8; 4];
        r.read_exact(&mut magic)?;
        if &magic != MAGIC {
            return Err(bad(format!("{}: not an .mfbq file", path.display())));
        }
        let ver = rd_u32(&mut r)?;
        if ver != VERSION {
            return Err(bad(format!("{}: version {ver}", path.display())));
        }
        let (nv, nf, nc, flags) = (
            rd_u32(&mut r)? as usize,
            rd_u32(&mut r)? as usize,
            rd_u32(&mut r)? as usize,
            rd_u32(&mut r)?,
        );
        let pos = rd_f32s(&mut r, nv * 3)?
            .chunks_exact(3)
            .map(|c| [c[0], c[1], c[2]])
            .collect();
        let sizes = rd_u32s(&mut r, nf)?;
        let corners = rd_u32s(&mut r, nc)?;
        if sizes.iter().map(|&s| s as usize).sum::<usize>() != nc {
            return Err(bad(format!(
                "{}: face sizes do not sum to C",
                path.display()
            )));
        }
        let normals = if flags & F_NORMALS != 0 {
            Some(
                rd_f32s(&mut r, nv * 3)?
                    .chunks_exact(3)
                    .map(|c| [c[0], c[1], c[2]])
                    .collect(),
            )
        } else {
            None
        };
        let uvs = if flags & F_UVS != 0 {
            Some(
                rd_f32s(&mut r, nc * 2)?
                    .chunks_exact(2)
                    .map(|c| [c[0], c[1]])
                    .collect(),
            )
        } else {
            None
        };
        let corner_normals = if flags & F_CORNER_NORMALS != 0 {
            Some(
                rd_f32s(&mut r, nc * 3)?
                    .chunks_exact(3)
                    .map(|c| [c[0], c[1], c[2]])
                    .collect(),
            )
        } else {
            None
        };
        Ok(MeshFile {
            pos,
            sizes,
            corners,
            normals,
            uvs,
            no_positions: flags & F_NO_POSITIONS != 0,
            corner_normals,
        })
    }

    /// Face offsets (`offsets[f]..offsets[f + 1]` are face `f`'s corners).
    pub fn offsets(&self) -> Vec<u32> {
        let mut o = Vec::with_capacity(self.sizes.len() + 1);
        o.push(0u32);
        let mut acc = 0u32;
        for &s in &self.sizes {
            acc += s;
            o.push(acc);
        }
        o
    }

    /// The faces as vertex-index lists.
    pub fn faces(&self) -> impl Iterator<Item = &[u32]> + '_ {
        let mut start = 0usize;
        self.sizes.iter().map(move |&s| {
            let f = &self.corners[start..start + s as usize];
            start += s as usize;
            f
        })
    }

    /// Builds a half-edge mesh (with positions `pos`, normally `self.pos`),
    /// with the UVs, if any, as the corner layer `uv0`. Non-manifold input is
    /// repaired by the builder; [`Topology`] reports it from the raw polygons.
    pub fn to_mesh(&self, pos: &[Point3]) -> Result<Mesh, String> {
        let (mut m, rep) = Mesh::from_flat_polygons(pos, &self.corners, &self.offsets())
            .map_err(|e| e.to_string())?;
        if let Some(uvs) = &self.uvs {
            let layer = m
                .add_attr(AttrDomain::Corner, meshforge::attr::UV0, AttrKind::Vec2)
                .as_vec2_mut()
                .expect("vec2 layer");
            for (h, &c) in rep.corner_origin.iter().enumerate() {
                if c != u32::MAX {
                    layer[h] = uvs[c as usize];
                }
            }
        }
        Ok(m)
    }
}

/// Edge-use topology of a polygon soup, independent of either tool's mesh
/// structure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Topology {
    /// Undirected edges.
    pub edges: usize,
    /// Edges used by exactly one face.
    pub boundary_edges: usize,
    /// Edges used by more than two faces.
    pub nonmanifold_edges: usize,
    /// Edges used by two faces in the same direction (inconsistent winding).
    pub misoriented_edges: usize,
}

impl Topology {
    /// Counts edge uses of `f`'s polygons.
    pub fn of(f: &MeshFile) -> Topology {
        use std::collections::HashMap;
        // (lo, hi) -> (uses lo->hi, uses hi->lo)
        let mut uses: HashMap<(u32, u32), (u32, u32)> = HashMap::with_capacity(f.corners.len());
        for face in f.faces() {
            let n = face.len();
            for k in 0..n {
                let (a, b) = (face[k], face[(k + 1) % n]);
                if a == b {
                    continue;
                }
                let e = uses.entry((a.min(b), a.max(b))).or_default();
                if a < b {
                    e.0 += 1;
                } else {
                    e.1 += 1;
                }
            }
        }
        let mut t = Topology {
            edges: uses.len(),
            ..Default::default()
        };
        for &(x, y) in uses.values() {
            match x + y {
                1 => t.boundary_edges += 1,
                2 if x != 1 => t.misoriented_edges += 1,
                2 => {}
                _ => t.nonmanifold_edges += 1,
            }
        }
        t
    }

    /// Closed oriented 2-manifold: every edge used once in each direction.
    pub fn closed(&self) -> bool {
        self.boundary_edges == 0 && self.nonmanifold_edges == 0 && self.misoriented_edges == 0
    }
}

/// Signed volume (divergence theorem, f64). Each polygon is fanned from
/// its centroid, so the result does not depend on which corner a tool lists
/// first (a first-corner fan of a non-planar quad does).
pub fn signed_volume(pos: &[Point3], f: &MeshFile) -> f64 {
    let p = |i: u32| pos[i as usize].map(|x| x as f64);
    let tet = |a: [f64; 3], b: [f64; 3], c: [f64; 3]| {
        (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
            + a[2] * (b[0] * c[1] - b[1] * c[0]))
            / 6.0
    };
    let mut v = 0.0;
    for face in f.faces() {
        let n = face.len();
        if n < 3 {
            continue;
        }
        if n == 3 {
            v += tet(p(face[0]), p(face[1]), p(face[2]));
            continue;
        }
        let mut c = [0f64; 3];
        for &i in face {
            let q = p(i);
            for k in 0..3 {
                c[k] += q[k] / n as f64;
            }
        }
        for k in 0..n {
            v += tet(c, p(face[k]), p(face[(k + 1) % n]));
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube() -> Mesh {
        let pos: Vec<Point3> = (0..8)
            .map(|k| [(k & 1) as f32, ((k >> 1) & 1) as f32, ((k >> 2) & 1) as f32])
            .collect();
        let faces = [
            [0u32, 4, 6, 2],
            [1, 3, 7, 5],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 2, 3, 1],
            [4, 5, 7, 6],
        ];
        Mesh::from_polygons(&pos, &faces).unwrap()
    }

    #[test]
    fn round_trip_and_topology() {
        let m = cube();
        let n = m.vertex_normals();
        let f = MeshFile::from_mesh(&m, Some(&n), None);
        let dir = std::env::temp_dir().join(format!("mfbq-test-{}", std::process::id()));
        f.write(&dir).unwrap();
        let g = MeshFile::read(&dir).unwrap();
        let _ = std::fs::remove_file(&dir);
        assert_eq!(f, g);
        let t = Topology::of(&g);
        assert!(t.closed());
        assert_eq!(t.edges, 12);
        assert!((signed_volume(&g.pos, &g) - 1.0).abs() < 1e-12);
        // An open, mis-wound pair of faces.
        let open = MeshFile {
            pos: g.pos.clone(),
            sizes: vec![3, 3],
            corners: vec![0, 1, 2, 0, 1, 3],
            ..Default::default()
        };
        let t = Topology::of(&open);
        assert_eq!((t.boundary_edges, t.misoriented_edges), (4, 1));
    }
}
