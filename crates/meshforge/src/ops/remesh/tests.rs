use super::*;
use crate::attr::{AttrData, AttrDomain, COLOR0, MATERIAL, UV0};
use crate::math::{length, sub};
use crate::ops::{join_meshes, signed_volume};
use crate::skin::{Influence, SkinWeights};
use crate::{HalfEdgeId, VertId};

fn remesh(m: &Mesh, h: f32) -> (Mesh, VoxelRemeshReport) {
    let (o, r) = voxel_remesh(m, &VoxelRemeshOptions::new(h)).unwrap();
    closed(&o);
    (o, r)
}

/// Closed, valid, no repeated edges, all quads unless simplified.
fn closed(m: &Mesh) {
    m.validate().unwrap();
    assert!(m.boundary_loops().is_empty());
    let mut e: Vec<(u32, u32)> = m
        .edges()
        .map(|e| {
            let (a, b) = m.edge_vertices(e);
            (a.0.min(b.0), a.0.max(b.0))
        })
        .collect();
    let n = e.len();
    e.sort_unstable();
    e.dedup();
    assert_eq!(e.len(), n, "two edges join the same vertices");
}

fn moved(m: &Mesh, d: [f32; 3]) -> Mesh {
    let mut m = m.clone();
    for p in m.positions_mut() {
        *p = crate::math::add(*p, d);
    }
    m
}

#[test]
fn cube_keeps_its_volume_and_place() {
    let m = Mesh::cube(1.0);
    let (o, r) = remesh(&m, 0.1);
    assert_eq!(r.closed_loops, 0);
    assert!(o.faces().all(|f| o.face_degree(f) == 4));
    assert_eq!(o.euler_characteristic(), 2);
    let v = signed_volume(&o);
    assert!((v - 1.0).abs() < 1e-3, "{v}");
    let b = o.bounding_box().unwrap();
    for a in 0..3 {
        assert!(
            (b.min[a] + 0.5).abs() < 1e-4 && (b.max[a] - 0.5).abs() < 1e-4,
            "{b:?}"
        );
    }
    // 11 layers of nodes a side: sharp edges and corners.
    assert_eq!(o.num_faces(), 726);
    assert_eq!(predict_voxel_faces(&m, 0.1), 726);
}

#[test]
fn sphere_is_close_to_its_source() {
    let m = Mesh::ico_sphere(1.0, 4);
    let h = 0.05;
    let (o, _) = remesh(&m, h);
    assert_eq!(o.euler_characteristic(), 2);
    for v in o.vertices() {
        let r = length(o.position(v));
        assert!((r - 1.0).abs() < 0.1 * h, "{r}");
    }
    let n = o.num_faces() as f64;
    let p = predict_voxel_faces(&m, h) as f64;
    assert!((0.9..=1.0).contains(&(n / p)), "{n} faces, predicted {p}");
}

/// Grid nodes exactly on faces, edges and corners of the source.
#[test]
fn nodes_on_the_surface() {
    for k in 1..=4 {
        // Nodes sit at odd halves of the voxel size.
        let m = Mesh::cube(1.0);
        let h = 1.0 / k as f32;
        for shift in [0.0, 0.5 * h, 0.25 * h] {
            let (o, _) = remesh(&moved(&m, [shift; 3]), h);
            assert_eq!(o.euler_characteristic(), 2);
        }
    }
}

#[test]
fn overlapping_parts_become_their_union() {
    let a = Mesh::cube(1.0);
    let b = moved(&a, [0.53, 0.47, 0.51]);
    let m = join_meshes(&[&a, &b]).unwrap();
    let (o, _) = remesh(&m, 0.05);
    assert_eq!(o.shell_ids().1, 1);
    assert_eq!(o.euler_characteristic(), 2);
    let want = 2.0 - 0.47 * 0.53 * 0.49;
    let v = signed_volume(&o);
    assert!((v - want).abs() < 0.03, "{v} want {want}");
}

#[test]
fn cavities_stay_and_inside_out_parts_are_solid() {
    let outer = Mesh::ico_sphere(1.0, 3);
    let mut inner = Mesh::ico_sphere(0.5, 3);
    crate::ops::flip_faces(&mut inner, None);
    let m = join_meshes(&[&outer, &inner]).unwrap();
    let (o, _) = remesh(&m, 0.08);
    assert_eq!(o.shell_ids().1, 2);
    assert!((signed_volume(&o) - signed_volume(&m)).abs() < 0.1);
    // Alone, the inside-out ball is still a ball, facing out.
    let (o, _) = remesh(&inner, 0.05);
    assert!(signed_volume(&o) > 0.4);
}

#[test]
fn open_input_is_closed() {
    // A cube without its lid.
    let mut m = Mesh::cube(1.0);
    let f = m.faces().next().unwrap();
    m.delete_face(f, true).unwrap();
    let (o, r) = remesh(&m, 0.1);
    assert_eq!(r.closed_loops, 1);
    let v = signed_volume(&o);
    assert!((v - 1.0).abs() < 1e-3, "{v}");
    // A flat sheet has no volume.
    let g = Mesh::grid(4, 4, 1.0, 1.0);
    let e = voxel_remesh(&g, &VoxelRemeshOptions::new(0.1)).unwrap_err();
    assert_eq!(e, VoxelRemeshError::Empty { open_loops: 1 });
    assert!(e.to_string().contains("solidify"), "{e}");
}

/// Six separate squares in the shape of a cube: the seams cancel.
#[test]
fn unwelded_seams_are_not_holes() {
    let c = Mesh::cube(1.0);
    let (mut p, mut f) = (Vec::new(), Vec::new());
    for x in c.faces() {
        let k = p.len() as u32;
        p.extend(c.face_vertices(x).map(|v| c.position(v)));
        f.push([k, k + 1, k + 2, k + 3]);
    }
    let m = Mesh::from_polygons(&p, &f).unwrap();
    assert_eq!(m.boundary_loops().len(), 6);
    let (o, r) = remesh(&m, 0.1);
    assert_eq!(r.closed_loops, 0);
    assert_eq!(o.num_faces(), 726);
}

#[test]
fn layers_follow_the_surface() {
    let mut m = Mesh::cube(2.0);
    // A colour and a weight that are linear in x, a material per face.
    let col: Vec<[f32; 4]> = m
        .positions()
        .iter()
        .map(|p| [(p[0] + 1.0) / 2.0, 0.25, 0.5, 1.0])
        .collect();
    m.set_attr(AttrDomain::Vertex, COLOR0, AttrData::Vec4(col.clone()))
        .unwrap();
    let from: Vec<[f32; 4]> = (0..m.halfedge_slots())
        .map(|h| col[m.from_vertex(HalfEdgeId(h as u32)).index()])
        .collect();
    m.set_attr(AttrDomain::Corner, "color1", AttrData::Vec4(from))
        .unwrap();
    m.add_attr(AttrDomain::Corner, UV0, crate::AttrKind::Vec2);
    let mat: Vec<i32> = (0..m.face_slots() as i32).collect();
    m.set_attr(AttrDomain::Face, MATERIAL, AttrData::I32(mat))
        .unwrap();
    let mut w = SkinWeights::new(0);
    for c in &col {
        w.push(&[
            Influence {
                bone: 3,
                weight: c[0],
            },
            Influence {
                bone: 5,
                weight: 1.0 - c[0],
            },
        ])
        .unwrap();
    }
    m.set_skin_weights(w).unwrap();
    // (Projecting needs a tree that the leanest builds leave out.)
    for project in [false, HAS_BVH] {
        let mut opt = VoxelRemeshOptions::new(0.13);
        opt.project = project;
        let (o, r) = voxel_remesh(&m, &opt).unwrap();
        closed(&o);
        assert_eq!(r.dropped_uvs, 1);
        assert!(o.attr(AttrDomain::Corner, UV0).is_none());
        let vc = o
            .attr(AttrDomain::Vertex, COLOR0)
            .unwrap()
            .as_vec4()
            .unwrap();
        let cc = o
            .attr(AttrDomain::Corner, "color1")
            .unwrap()
            .as_vec4()
            .unwrap();
        let sw = o.skin_weights().unwrap();
        for v in o.vertices() {
            let want = (o.position(v)[0] + 1.0) / 2.0;
            // Corner-cutting vertices read the nearest surface point.
            assert!(
                (vc[v.index()][0] - want).abs() < 0.05,
                "{:?} {want}",
                vc[v.index()]
            );
            let h = o.vertex_halfedge(v).unwrap();
            assert_eq!(cc[h.index()], vc[v.index()]);
            let s: f32 = sw.get(v.index()).iter().map(|i| i.weight).sum();
            assert!((s - 1.0).abs() < 1e-5);
            let b3 = sw
                .get(v.index())
                .iter()
                .find(|i| i.bone == 3)
                .map_or(0.0, |i| i.weight);
            assert!((b3 - want).abs() < 0.05);
        }
        // Quads in the middle of a side keep that side's material.
        let mats = o
            .attr(AttrDomain::Face, MATERIAL)
            .unwrap()
            .as_i32()
            .unwrap();
        let mut seen = 0;
        for f in o.faces() {
            let c = o.face_centroid(f);
            let k = (0..3)
                .max_by(|&a, &b| c[a].abs().total_cmp(&c[b].abs()))
                .unwrap();
            if (0..3).any(|a| a != k && c[a].abs() > 0.8) {
                continue;
            }
            let src = m
                .faces()
                .find(|&g| m.face_normal(g)[k] * c[k].signum() > 0.9)
                .unwrap();
            assert_eq!(mats[f.index()], src.0 as i32);
            seen += 1;
        }
        assert!(seen > 100);
    }
}

#[test]
fn projected_vertices_lie_on_the_source() {
    if !HAS_BVH {
        return;
    }
    let m = Mesh::cube(1.0);
    let mut o = VoxelRemeshOptions::new(0.09);
    o.project = true;
    let (o, _) = voxel_remesh(&m, &o).unwrap();
    closed(&o);
    for v in o.vertices() {
        let p = o.position(v);
        let d = (0..3).map(|a| p[a].abs()).fold(0.0, f32::max);
        assert!((d - 0.5).abs() < 1e-5, "{p:?}");
    }
}

#[cfg(feature = "decimate")]
#[test]
fn adaptivity_simplifies_flat_sides() {
    let m = Mesh::cube(1.0);
    let mut o = VoxelRemeshOptions::new(0.05);
    let (even, _) = voxel_remesh(&m, &o).unwrap();
    o.adaptivity = 0.2;
    let (few, _) = voxel_remesh(&m, &o).unwrap();
    closed(&few);
    assert!(
        few.num_faces() * 3 < even.num_faces(),
        "{}",
        few.num_faces()
    );
    let v = signed_volume(&few);
    assert!((v - 1.0).abs() < 0.06, "{v}");
}

#[test]
fn limits_and_bad_options() {
    let m = Mesh::cube(1.0);
    let run = |f: &dyn Fn(&mut VoxelRemeshOptions)| {
        let mut o = VoxelRemeshOptions::new(0.1);
        f(&mut o);
        voxel_remesh(&m, &o).map(|x| x.0.num_faces())
    };
    for v in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        assert!(matches!(
            run(&|o| o.voxel_size = v),
            Err(VoxelRemeshError::BadVoxelSize(_))
        ));
    }
    assert!(matches!(
        run(&|o| o.adaptivity = 1.5),
        Err(VoxelRemeshError::BadAdaptivity(_))
    ));
    assert_eq!(
        voxel_remesh(&Mesh::new(), &VoxelRemeshOptions::new(1.0)),
        Err(VoxelRemeshError::NoFaces)
    );
    // Over the face limit: the size it suggests fits.
    let Err(VoxelRemeshError::TooManyFaces {
        faces, voxel_size, ..
    }) = run(&|o| o.max_faces = Some(100))
    else {
        panic!("not refused");
    };
    assert_eq!(faces, 726);
    let n = run(&|o| {
        o.voxel_size = voxel_size;
        o.max_faces = Some(100);
    });
    assert!(n.is_ok(), "{voxel_size}: {n:?}");
    // Memory, then the grid's length.
    let e = run(&|o| o.voxel_size = 0.0004).unwrap_err();
    let VoxelRemeshError::TooMuchMemory {
        bytes, voxel_size, ..
    } = e
    else {
        panic!("{e:?}");
    };
    assert!(bytes > DEFAULT_MEMORY && voxel_size > 0.0004);
    let e = run(&|o| o.voxel_size = 1e-7).unwrap_err();
    let VoxelRemeshError::TooFine { min_voxel_size, .. } = e else {
        panic!("{e:?}");
    };
    assert!((6e-5..7e-5).contains(&min_voxel_size), "{min_voxel_size}");
    // A box and a plank thinner than a voxel keep their size.
    for size in [[0.01, 0.01, 0.01], [2.0, 0.03, 3.0]] {
        let mut m = Mesh::cube(1.0);
        for p in m.positions_mut() {
            for a in 0..3 {
                p[a] *= size[a];
            }
        }
        let (o, _) = remesh(&m, 1.0);
        let b = o.bounding_box().unwrap().size();
        for a in 0..3 {
            assert!((b[a] - size[a]).abs() < 1e-4, "{b:?}");
        }
    }
}

/// Noise surfaces, random triangle soup and thin diagonal sheets: always
/// closed, whatever the ambiguous cells.
#[test]
fn hard_input_stays_manifold() {
    let mut s = 0x9e37_79b9_7f4a_7c15u64;
    let mut rnd = || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s >> 40) as f32 / (1u64 << 24) as f32
    };
    for round in 0..24 {
        // Many small random tetrahedra: random inside nodes.
        let mut p = Vec::new();
        let mut f = Vec::new();
        for _ in 0..60 {
            let c = [rnd(), rnd(), rnd()];
            let k = p.len() as u32;
            for _ in 0..4 {
                p.push([c[0] + 0.3 * rnd(), c[1] + 0.3 * rnd(), c[2] + 0.3 * rnd()]);
            }
            f.extend([
                [k, k + 2, k + 1],
                [k, k + 1, k + 3],
                [k + 1, k + 2, k + 3],
                [k + 2, k, k + 3],
            ]);
        }
        let m = Mesh::from_polygons(&p, &f).unwrap();
        remesh(&m, 0.05 + 0.002 * round as f32);
        // The same with faces missing: open pieces.
        f.retain(|_| rnd() > 0.2);
        let m = Mesh::from_polygons(&p, &f).unwrap();
        remesh(&m, 0.05);
    }
}

/// Any set of inside nodes: drive the cells directly with unit cubes about
/// random nodes, so every ambiguous pattern occurs next to every other.
#[test]
fn random_nodes_stay_manifold() {
    let mut s = 7u64;
    for _ in 0..12 {
        let mut parts = Vec::new();
        let cube = Mesh::cube(0.4);
        for x in 0..6 {
            for y in 0..6 {
                for z in 0..6 {
                    s ^= s << 13;
                    s ^= s >> 7;
                    s ^= s << 17;
                    if s >> 33 & 1 == 1 {
                        parts.push(moved(
                            &cube,
                            [x as f32 + 0.5, y as f32 + 0.5, z as f32 + 0.5],
                        ));
                    }
                }
            }
        }
        let m = join_meshes(&parts.iter().collect::<Vec<_>>()).unwrap();
        let (o, _) = remesh(&m, 1.0);
        let c = o.position(VertId(0));
        assert!(length(sub(c, [3.0; 3])) < 8.0);
    }
}

#[test]
fn far_from_the_origin() {
    let m = moved(&Mesh::cube(1.0), [4000.0, -4000.0, 1000.0]);
    let (o, _) = remesh(&m, 0.1);
    assert_eq!(o.euler_characteristic(), 2);
    assert_eq!(o.num_faces(), 726);
}

/// A bump one node high on a thick part is evened out; a rod as thin keeps
/// its length, and so does a narrow gap.
#[test]
fn bumps_go_and_thin_parts_stay() {
    let boxed = |size: [f32; 3], at: [f32; 3]| {
        let mut m = Mesh::cube(1.0);
        for p in m.positions_mut() {
            for a in 0..3 {
                p[a] = p[a] * size[a] + at[a];
            }
        }
        m
    };
    let thick = boxed([1.0; 3], [0.0; 3]);
    let top = |part: &Mesh| {
        let m = join_meshes(&[&thick, part]).unwrap();
        let (o, _) = remesh(&m, 0.1);
        o.bounding_box().unwrap().size()[1]
    };
    let bump = top(&boxed([0.1, 0.12, 0.1], [0.0, 0.54, 0.0]));
    assert!(bump < 1.05, "{bump}");
    let rod = top(&boxed([0.1, 0.8, 0.1], [0.0, 0.8, 0.0]));
    assert!((1.6..1.71).contains(&rod), "{rod}");
    // Two thick boxes 1.5 voxels apart stay two shells.
    let m = join_meshes(&[&thick, &boxed([1.0; 3], [1.15, 0.0, 0.0])]).unwrap();
    let (o, _) = remesh(&m, 0.1);
    let v = signed_volume(&o);
    assert!((1.9..2.05).contains(&v), "{v}");
}

/// The surface's own pairing gives the mesh the builder makes from the same
/// faces, half-edge for half-edge.
#[test]
fn pairing_matches_the_builder() {
    let a = Mesh::ico_sphere(1.0, 3);
    let m = join_meshes(&[&a, &moved(&a, [0.7, 0.4, 0.3])]).unwrap();
    let (o, _) = remesh(&m, 0.11);
    let faces: Vec<Vec<u32>> = o
        .faces()
        .map(|f| o.face_vertices(f).map(|v| v.0).collect())
        .collect();
    let b = Mesh::from_polygons(o.positions(), &faces).unwrap();
    assert!(o == b);
}
