//! Flat triangle-soup view: positions + optional normals + `u32` indices.
//!
//! Use it when only a triangle list is needed (rendering, export, BVH input):
//! it costs no half-edge construction. Convert with [`TriMesh::to_mesh`] /
//! [`Mesh::to_tri_mesh`] when topology is needed.

use crate::attr::{AttrData, AttrDomain, NORMAL};
use crate::math::{angle, cross, normalize, sub, Aabb, Point3, Vec3};
use crate::mesh::{flatten::flatten, BuildError, Mesh};

/// An indexed triangle list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TriMesh {
    /// Vertex positions.
    pub positions: Vec<Point3>,
    /// Optional per-vertex normals (same length as `positions`).
    pub normals: Option<Vec<Vec3>>,
    /// Triangle vertex indices, 3 per triangle, CCW = front.
    pub indices: Vec<u32>,
}

impl TriMesh {
    /// Number of triangles.
    pub fn num_triangles(&self) -> usize {
        self.indices.len() / 3
    }

    /// Checks index count/range and normal count.
    pub fn validate(&self) -> Result<(), BuildError> {
        if self.indices.len() % 3 != 0 {
            return Err(BuildError::BadIndexCount(self.indices.len()));
        }
        if let Some(i) = self
            .indices
            .iter()
            .position(|&i| i as usize >= self.positions.len())
        {
            return Err(BuildError::IndexOutOfRange {
                face: i / 3,
                index: self.indices[i],
            });
        }
        if self
            .normals
            .as_ref()
            .is_some_and(|n| n.len() != self.positions.len())
        {
            return Err(BuildError::BadIndexCount(self.indices.len()));
        }
        Ok(())
    }

    /// Computes angle-weighted vertex normals directly on the soup (no
    /// topology; vertices are shared only where indices are shared).
    /// Out-of-range triangles are skipped.
    pub fn compute_normals(&mut self) {
        let mut acc = vec![[0.0f32; 3]; self.positions.len()];
        let np = self.positions.len();
        for t in self.indices.chunks_exact(3) {
            if t.iter().any(|&i| i as usize >= np) {
                continue;
            }
            let p = [0, 1, 2].map(|k| self.positions[t[k] as usize]);
            let n = normalize(cross(sub(p[1], p[0]), sub(p[2], p[0])));
            for k in 0..3 {
                let a = angle(sub(p[(k + 1) % 3], p[k]), sub(p[(k + 2) % 3], p[k]));
                let s = &mut acc[t[k] as usize];
                for c in 0..3 {
                    s[c] += n[c] * a;
                }
            }
        }
        self.normals = Some(acc.into_iter().map(normalize).collect());
    }

    /// Bounding box of all positions.
    pub fn bounding_box(&self) -> Option<Aabb> {
        Aabb::from_points(self.positions.iter().copied())
    }

    /// Builds a half-edge [`Mesh`] (non-manifold input is repaired per the
    /// builder policy). Normals, if present, become the vertex `normal` layer.
    pub fn to_mesh(&self) -> Result<Mesh, BuildError> {
        if self
            .normals
            .as_ref()
            .is_some_and(|n| n.len() != self.positions.len())
        {
            return Err(BuildError::BadIndexCount(self.indices.len()));
        }
        match &self.normals {
            None => Mesh::from_triangles(&self.positions, &self.indices),
            Some(n) => {
                let (mut m, r) = Mesh::from_triangles_with_report(&self.positions, &self.indices)?;
                let layer: Vec<Vec3> = r.vertex_origin.iter().map(|&o| n[o as usize]).collect();
                m.set_attr(AttrDomain::Vertex, NORMAL, AttrData::Vec3(layer))
                    .expect("length matches");
                Ok(m)
            }
        }
    }
}

impl Mesh {
    /// Flat triangle list with normals. Normals come from the corner `normal`
    /// layer (vertices are split where corner normals differ), else the vertex
    /// `normal` layer, else are computed (angle-weighted). Tombstones are skipped.
    pub fn to_tri_mesh(&self) -> TriMesh {
        let corner_n = self
            .attr(AttrDomain::Corner, NORMAL)
            .and_then(|a| a.as_vec3().map(|_| a));
        let layers: Vec<&AttrData> = corner_n.into_iter().collect();
        let flat = flatten(self, &layers);
        let positions: Vec<Point3> = flat
            .vert_src
            .iter()
            .map(|&v| self.pos[v as usize])
            .collect();
        let normals: Vec<Vec3> = if let Some(cn) = corner_n.and_then(|a| a.as_vec3()) {
            flat.corner_src
                .iter()
                .zip(&flat.vert_src)
                .map(|(&c, _)| {
                    if c == u32::MAX {
                        [0.0; 3]
                    } else {
                        cn[c as usize]
                    }
                })
                .collect()
        } else if let Some(vn) = self
            .attr(AttrDomain::Vertex, NORMAL)
            .and_then(|a| a.as_vec3())
        {
            flat.vert_src.iter().map(|&v| vn[v as usize]).collect()
        } else {
            let vn = self.vertex_normals();
            flat.vert_src.iter().map(|&v| vn[v as usize]).collect()
        };
        let indices = flat.tris.iter().flatten().copied().collect();
        TriMesh {
            positions,
            normals: Some(normals),
            indices,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_trimesh() {
        let cube = Mesh::cube(1.0);
        let t = cube.to_tri_mesh();
        t.validate().unwrap();
        assert_eq!(t.num_triangles(), 12);
        assert_eq!(t.positions.len(), 8);
        let m = t.to_mesh().unwrap();
        m.validate().unwrap();
        assert_eq!(
            (m.num_vertices(), m.num_faces(), m.euler_characteristic()),
            (8, 12, 2)
        );
        assert!(m.attr(AttrDomain::Vertex, NORMAL).is_some());
        let mut t2 = TriMesh {
            positions: t.positions.clone(),
            normals: None,
            indices: t.indices.clone(),
        };
        t2.compute_normals();
        for (a, b) in t2.normals.unwrap().iter().zip(t.normals.as_ref().unwrap()) {
            assert!(crate::math::dot(*a, *b) > 0.999);
        }
    }

    #[test]
    fn bad_input() {
        let t = TriMesh {
            positions: vec![[0.0; 3]],
            normals: None,
            indices: vec![0, 0, 1],
        };
        assert!(t.validate().is_err());
        assert!(t.to_mesh().is_err());
    }
}
