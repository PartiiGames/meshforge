//! Per-corner normals with hard edges: flat, smooth, or auto-smooth by angle.
//!
//! A corner is a (face, vertex) pair, stored on the half-edge that leaves the
//! vertex inside the face (see [`crate::attr`]). Corners around a vertex are
//! grouped into smooth fans: two faces sharing an edge join their corners at
//! both edge ends when the edge is smooth. Each fan gets the angle-weighted
//! average of its faces' normals (the same weighting as
//! [`Mesh::vertex_normals`](crate::Mesh::vertex_normals)).
//!
//! * [`NormalMode::Flat`]: every edge is hard; corners take their face normal.
//! * [`NormalMode::Smooth`]: every interior edge is smooth.
//! * [`NormalMode::Auto`]: an interior edge is smooth when the angle between
//!   its two face normals is at most `angle_deg`. A cube stays a cube, a
//!   finely tessellated sphere stays round.
//!
//! Open boundaries always separate fans. Writing the result as a corner
//! `normal` layer makes exporters split vertices exactly at the hard edges.

use crate::math::{add, dot, normalize, scale, sub, Vec3};
use crate::mesh::{Mesh, DEAD, NONE};
use crate::ops::util::fill;

/// How hard edges are chosen for [`corner_normals`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NormalMode {
    /// Faceted: every corner has its face's normal.
    Flat,
    /// Smooth across every interior edge.
    Smooth,
    /// Smooth across edges whose dihedral angle (between face normals) is at
    /// most this many degrees; hard elsewhere.
    Auto {
        /// Threshold in degrees (0..=180).
        angle_deg: f32,
    },
}

/// Unit normal per corner, indexed by half-edge slot (`halfedge_slots()`
/// entries; boundary and deleted half-edges get zero).
///
/// Each corner's fan is found by walking around its vertex across smooth
/// edges, and the fan's weighted face normals are summed in half-edge order,
/// so every corner is independent (parallel with `rayon`) and the result is
/// the same, bit for bit, as merging fans across the whole mesh first.
pub fn corner_normals(mesh: &Mesh, mode: NormalMode) -> Vec<Vec3> {
    let nh = mesh.he.len();
    let fnorm = mesh.face_normals();
    let mut out = vec![[0.0f32; 3]; nh];
    let he = &mesh.he;
    let face_of = |h: usize| -> Option<usize> {
        let x = he[h];
        (x.from != DEAD && x.face != NONE).then_some(x.face as usize)
    };
    if let NormalMode::Flat = mode {
        fill(&mut out, |h| face_of(h).map_or([0.0; 3], |f| fnorm[f]));
        return out;
    }
    let cos_thr = match mode {
        NormalMode::Auto { angle_deg } => angle_deg.clamp(0.0, 180.0).to_radians().cos(),
        _ => -2.0,
    };
    // Whether the edge of half-edge `h` joins its two faces' fans.
    let smooth = |h: u32| -> bool {
        match (face_of(h as usize), face_of((h ^ 1) as usize)) {
            // Within a tolerance so coplanar faces always join.
            (Some(f1), Some(f2)) => dot(fnorm[f1], fnorm[f2]) + 1e-6 >= cos_thr,
            _ => false,
        }
    };
    // Each corner's angle-weighted face normal.
    let mut w = vec![[0.0f32; 3]; nh];
    fill(&mut w, |h| {
        let Some(f) = face_of(h) else {
            return [0.0; 3];
        };
        let x = he[h];
        let p = mesh.pos[x.from as usize];
        let a = normalize(sub(mesh.pos[he[h ^ 1].from as usize], p));
        let b = normalize(sub(mesh.pos[he[x.prev as usize].from as usize], p));
        let ang = dot(a, b).clamp(-1.0, 1.0).acos();
        scale(fnorm[f], ang)
    });
    fill(&mut out, |h| {
        let Some(f) = face_of(h) else {
            return [0.0; 3];
        };
        // The fan: forwards across this corner's outgoing edge
        // (c -> next(twin c)), backwards across its incoming edge
        // (c -> twin(prev c)), each while the edge is smooth.
        let mut small = [0u32; 32];
        let mut big: Vec<u32> = Vec::new();
        let mut k = 0usize;
        let mut push = |c: u32| {
            if k < small.len() {
                small[k] = c;
            } else {
                if big.is_empty() {
                    big.extend_from_slice(&small);
                }
                big.push(c);
            }
            k += 1;
        };
        let h0 = h as u32;
        push(h0);
        let mut c = h0;
        let mut closed = false;
        while smooth(c) {
            c = he[(c ^ 1) as usize].next;
            if c == h0 {
                closed = true;
                break;
            }
            push(c);
        }
        if !closed {
            let mut c = h0;
            loop {
                let p = he[c as usize].prev;
                if !smooth(p) {
                    break;
                }
                c = p ^ 1;
                if c == h0 {
                    break;
                }
                push(c);
            }
        }
        let members: &mut [u32] = if k <= small.len() { &mut small[..k] } else { &mut big[..] };
        members.sort_unstable();
        let mut acc = [0.0f32; 3];
        for &m in members.iter() {
            acc = add(acc, w[m as usize]);
        }
        let n = normalize(acc);
        if n == [0.0; 3] {
            fnorm[f]
        } else {
            n
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FaceId;

    fn find(parent: &mut [u32], mut x: u32) -> u32 {
        while parent[x as usize] != x {
            let p = parent[parent[x as usize] as usize];
            parent[x as usize] = p;
            x = p;
        }
        x
    }

    fn union(parent: &mut [u32], a: u32, b: u32) {
        let (ra, rb) = (find(parent, a), find(parent, b));
        if ra != rb {
            parent[ra.max(rb) as usize] = ra.min(rb);
        }
    }

    /// The previous whole-mesh version (union-find over smooth edges, sums
    /// in half-edge order): the reference the per-corner fans must match.
    fn corner_normals_union_find(mesh: &Mesh, mode: NormalMode) -> Vec<Vec3> {

    let nh = mesh.he.len();
    let fnorm = mesh.face_normals();
    let mut out = vec![[0.0f32; 3]; nh];
    let face_of = |h: usize| -> Option<usize> {
        let x = mesh.he[h];
        (x.from != DEAD && x.face != NONE).then_some(x.face as usize)
    };
    if let NormalMode::Flat = mode {
        for h in 0..nh {
            if let Some(f) = face_of(h) {
                out[h] = fnorm[f];
            }
        }
        return out;
    }
    let cos_thr = match mode {
        NormalMode::Auto { angle_deg } => angle_deg.clamp(0.0, 180.0).to_radians().cos(),
        _ => -2.0,
    };
    let mut parent: Vec<u32> = (0..nh as u32).collect();
    for e in 0..nh / 2 {
        let (h, t) = (2 * e, 2 * e + 1);
        let (Some(f1), Some(f2)) = (face_of(h), face_of(t)) else {
            continue;
        };
        // Within a tolerance so coplanar faces always join.
        if dot(fnorm[f1], fnorm[f2]) + 1e-6 < cos_thr {
            continue;
        }
        // Corner of f2 at from(h) is next(t); corner of f1 at from(t) is next(h).
        union(&mut parent, h as u32, mesh.he[t].next);
        union(&mut parent, t as u32, mesh.he[h].next);
    }
    let mut acc = vec![[0.0f32; 3]; nh];
    for h in 0..nh {
        let Some(f) = face_of(h) else { continue };
        let x = mesh.he[h];
        let p = mesh.pos[x.from as usize];
        let a = normalize(sub(mesh.pos[mesh.he[h ^ 1].from as usize], p));
        let b = normalize(sub(mesh.pos[mesh.he[x.prev as usize].from as usize], p));
        let ang = dot(a, b).clamp(-1.0, 1.0).acos();
        let r = find(&mut parent, h as u32) as usize;
        acc[r] = add(acc[r], scale(fnorm[f], ang));
    }
    for h in 0..nh {
        if let Some(f) = face_of(h) {
            let r = find(&mut parent, h as u32) as usize;
            let n = normalize(acc[r]);
            out[h] = if n == [0.0; 3] { fnorm[f] } else { n };
        }
    }
    out
}

    /// Per-corner fans give the union-find result bit for bit: closed
    /// meshes, open borders, hard creases at several angles, a bow tie,
    /// tombstones, n-gons and a subdivided, solidified, folded sheet.
    #[test]
    fn fans_match_union_find_bit_for_bit() {
        let mut meshes = vec![
            Mesh::cube(1.0),
            Mesh::uv_sphere(1.0, 24, 12),
            Mesh::cylinder(1.0, 2.0, 16, true),
            Mesh::torus(1.0, 0.3, 24, 12),
        ];
        let mut g = Mesh::grid(12, 9, 2.0, 1.5);
        for p in g.positions_mut() {
            p[2] = 0.4 * (p[0] * 5.0).sin() * (p[1] * 3.0).cos();
        }
        meshes.push(g.clone());
        let mut holed = g.clone();
        for f in [5u32, 6, 30, 31, 44] {
            holed.delete_face(FaceId(f), false).unwrap();
        }
        meshes.push(holed);
        let mut bow = Mesh::grid(2, 2, 1.0, 1.0);
        for f in [0u32, 3] {
            bow.delete_face(FaceId(f), true).unwrap();
        }
        meshes.push(bow);
        let ring: Vec<[f32; 3]> = (0..9)
            .map(|i| {
                let a = i as f32 * std::f32::consts::TAU / 9.0;
                [a.cos(), a.sin(), 0.1 * (3.0 * a).sin()]
            })
            .collect();
        meshes.push(Mesh::from_polygons(&ring, &[(0..9u32).collect::<Vec<_>>()]).unwrap());
        #[cfg(feature = "modifiers")]
        {
            let mut sheet = g.clone();
            crate::ops::subdivide_catmull_clark(&mut sheet, 1);
            let o = crate::modifiers::SolidifyOptions {
                thickness: 0.01,
                offset: 0.0,
                even_thickness: false,
                fill_rim: true,
            };
            crate::modifiers::solidify(&mut sheet, &o).unwrap();
            meshes.push(sheet);
        }
        for m in &meshes {
            for mode in [
                NormalMode::Flat,
                NormalMode::Smooth,
                NormalMode::Auto { angle_deg: 0.0 },
                NormalMode::Auto { angle_deg: 10.0 },
                NormalMode::Auto { angle_deg: 30.0 },
                NormalMode::Auto { angle_deg: 89.0 },
                NormalMode::Auto { angle_deg: 180.0 },
            ] {
                let a = corner_normals(m, mode);
                let b = corner_normals_union_find(m, mode);
                assert!(
                    a.iter().zip(&b).all(|(x, y)| x.map(f32::to_bits) == y.map(f32::to_bits)),
                    "{mode:?}"
                );
            }
        }
    }

    fn distinct(m: &Mesh, n: &[Vec3]) -> usize {
        let mut keys: Vec<(u32, [u32; 3])> = Vec::new();
        for f in m.faces() {
            for h in m.face_halfedges(f) {
                let v = m.from_vertex(h).raw();
                keys.push((v, n[h.index()].map(|x| (x * 1e4).round().to_bits())));
            }
        }
        keys.sort_unstable();
        keys.dedup();
        keys.len()
    }

    #[test]
    fn cube_flat_auto_smooth() {
        let m = Mesh::cube(1.0);
        let flat = corner_normals(&m, NormalMode::Flat);
        let auto = corner_normals(&m, NormalMode::Auto { angle_deg: 30.0 });
        let smooth = corner_normals(&m, NormalMode::Smooth);
        assert_eq!(distinct(&m, &flat), 24);
        assert_eq!(distinct(&m, &auto), 24);
        assert_eq!(distinct(&m, &smooth), 8);
        for f in m.faces() {
            for h in m.face_halfedges(f) {
                assert_eq!(auto[h.index()], m.face_normal(FaceId::new(f.raw())));
            }
        }
    }

    #[test]
    fn sphere_auto_is_smooth() {
        let m = Mesh::uv_sphere(1.0, 32, 16);
        let auto = corner_normals(&m, NormalMode::Auto { angle_deg: 30.0 });
        assert_eq!(distinct(&m, &auto), m.num_vertices());
    }

    #[test]
    fn cylinder_auto_splits_caps_only() {
        let m = Mesh::cylinder(1.0, 2.0, 32, true);
        let auto = corner_normals(&m, NormalMode::Auto { angle_deg: 30.0 });
        // Each rim vertex: one smooth side fan + one cap corner.
        assert_eq!(distinct(&m, &auto), 2 * m.num_vertices());
    }
}
