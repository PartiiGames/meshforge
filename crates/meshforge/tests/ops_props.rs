//! Property tests for edit ops: random primitives, grids and non-manifold
//! polygon soups (repaired by the builder, like the hlab imports) go through
//! random op sequences; every step must validate, keep attribute layers and
//! skin weights in sync, and respect the expected Euler characteristic.

use meshforge::attr::{AttrDomain, AttrKind, UV0};
use meshforge::ops::{
    extrude_faces, loop_cut, merge_by_distance, mirror, recompute_normals, subdivide_catmull_clark,
    Axis, MirrorOptions,
};
use meshforge::{EdgeId, FaceId, Influence, Mesh, Point3, SkinWeights};
use proptest::prelude::*;

/// Positions on a coarse lattice so coincident points and shared edges are common.
fn soup() -> impl Strategy<Value = (Vec<Point3>, Vec<Vec<u32>>)> {
    prop::collection::vec(
        (0i8..4, 0i8..4, 0i8..3).prop_map(|(x, y, z)| [x as f32, y as f32, z as f32]),
        3..24,
    )
    .prop_flat_map(|p| {
        let n = p.len() as u32;
        let faces = prop::collection::vec(prop::collection::vec(0..n, 3..6), 1..30);
        (Just(p), faces)
    })
}

#[derive(Clone, Debug)]
enum Base {
    Grid(u32, u32),
    Sphere(u32, u32),
    Cylinder(u32, bool),
    Cube,
    Soup(Vec<Point3>, Vec<Vec<u32>>),
}

fn base() -> impl Strategy<Value = Base> {
    prop_oneof![
        (1u32..6, 1u32..6).prop_map(|(a, b)| Base::Grid(a, b)),
        (3u32..8, 2u32..6).prop_map(|(a, b)| Base::Sphere(a, b)),
        (3u32..8, any::<bool>()).prop_map(|(a, b)| Base::Cylinder(a, b)),
        Just(Base::Cube),
        soup().prop_map(|(p, f)| Base::Soup(p, f)),
    ]
}

/// Adds skin weights, a vertex scalar and (if missing) UVs, so every op has
/// every kind of data to carry.
fn decorate(mut m: Mesh) -> Mesh {
    let n = m.vertex_slots();
    let mut w = SkinWeights::new(n);
    for v in 0..n {
        let b = (v % 5) as u16;
        w.set(
            v,
            &[
                Influence {
                    bone: b,
                    weight: 0.7,
                },
                Influence {
                    bone: b + 1,
                    weight: 0.3,
                },
            ],
        )
        .unwrap();
    }
    m.set_skin_weights(w).unwrap();
    let s = m.add_attr(AttrDomain::Vertex, "temp", AttrKind::F32);
    for (i, x) in s.as_f32_mut().unwrap().iter_mut().enumerate() {
        *x = i as f32;
    }
    if m.attr(AttrDomain::Corner, UV0).is_none() {
        let p: Vec<Point3> = m.positions().to_vec();
        let mut uv = vec![[0.0f32; 2]; m.halfedge_slots()];
        for h in m.halfedges() {
            let q = p[m.from_vertex(h).index()];
            uv[h.index()] = [q[0], q[1]];
        }
        m.set_attr(AttrDomain::Corner, UV0, meshforge::AttrData::Vec2(uv))
            .unwrap();
    }
    m.add_attr(AttrDomain::Face, "material", AttrKind::I32);
    m
}

fn build(b: &Base) -> Mesh {
    let m = match b {
        Base::Grid(a, c) => Mesh::grid(*a, *c, 2.0, 1.0),
        Base::Sphere(a, c) => Mesh::uv_sphere(1.0, *a, *c),
        Base::Cylinder(a, c) => Mesh::cylinder(1.0, 2.0, *a, *c),
        Base::Cube => Mesh::cube(1.0),
        Base::Soup(p, f) => Mesh::from_polygons(p, f).unwrap(),
    };
    decorate(m)
}

#[derive(Clone, Debug)]
enum Op {
    Extrude(u64, f32),
    Subdivide(u32),
    Mirror(u8, bool, f32),
    Merge(f32),
    LoopCut(u32, u32, f32),
    Normals,
    Compact,
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        (any::<u64>(), -1.0f32..1.0).prop_map(|(s, d)| Op::Extrude(s, d)),
        (1u32..3).prop_map(Op::Subdivide),
        (0u8..3, any::<bool>(), 0.0f32..2.5).prop_map(|(a, m, o)| Op::Mirror(a, m, o)),
        prop_oneof![Just(0.0f32), 0.0f32..0.6].prop_map(Op::Merge),
        (any::<u32>(), 1u32..4, 0.0f32..1.0).prop_map(|(e, c, f)| Op::LoopCut(e, c, f)),
        Just(Op::Normals),
        Just(Op::Compact),
    ]
}

fn check(m: &Mesh, what: &str) -> Result<(), TestCaseError> {
    if let Err(e) = m.validate() {
        return Err(TestCaseError::fail(format!("{what}: {e:?}")));
    }
    if let Some(w) = m.skin_weights() {
        for v in m.vertices() {
            let i = w.get(v.index());
            if !i.is_empty() {
                let s: f32 = i.iter().map(|x| x.weight).sum();
                prop_assert!((s - 1.0).abs() < 1e-3, "{}: weights sum {}", what, s);
            }
        }
    }
    for p in m.vertices().map(|v| m.position(v)) {
        prop_assert!(
            p.iter().all(|x| x.is_finite()),
            "{}: non-finite position",
            what
        );
    }
    Ok(())
}

fn apply(m: &mut Mesh, op: &Op) -> Result<(), TestCaseError> {
    let chi = m.euler_characteristic();
    let (nf, nv) = (m.num_faces(), m.num_vertices());
    match op {
        Op::Extrude(seed, d) => {
            let faces: Vec<FaceId> = m
                .faces()
                .filter(|f| (seed.rotate_left(f.raw() % 64)) & 1 == 1)
                .collect();
            let r = extrude_faces(m, &faces, *d).unwrap();
            check(m, "extrude")?;
            prop_assert_eq!(m.euler_characteristic(), chi);
            prop_assert_eq!(m.num_faces(), nf + r.side_faces.len());
            prop_assert_eq!(m.num_vertices(), nv + r.new_vertices.len());
            prop_assert_eq!(r.top_faces.len(), faces.len());
        }
        Op::Subdivide(l) => {
            if nf > 300 {
                return Ok(());
            }
            let corners: usize = m.faces().map(|f| m.face_degree(f)).sum();
            let r = subdivide_catmull_clark(m, *l);
            check(m, "subdivide")?;
            prop_assert_eq!(m.euler_characteristic(), chi);
            prop_assert_eq!(r.face_origin.len(), m.num_faces());
            if *l == 1 {
                prop_assert_eq!(m.num_faces(), corners);
            }
            prop_assert!(m.faces().all(|f| m.face_degree(f) == 4));
        }
        Op::Mirror(a, merge, origin) => {
            if nf > 2000 {
                return Ok(());
            }
            let axis = [Axis::X, Axis::Y, Axis::Z][*a as usize];
            let opts = MirrorOptions {
                axis,
                origin: *origin,
                merge: *merge,
                merge_distance: 0.01,
                bone_map: None,
            };
            let r = mirror(m, &opts);
            check(m, "mirror")?;
            prop_assert_eq!(m.num_faces(), 2 * nf);
            prop_assert_eq!(m.num_vertices(), 2 * nv - r.merged_vertices);
            if !*merge {
                prop_assert_eq!(m.euler_characteristic(), 2 * chi);
            }
        }
        Op::Merge(d) => {
            let r = merge_by_distance(m, *d);
            check(m, "merge")?;
            prop_assert!(m.num_faces() + r.removed_faces <= nf);
            for (old, new) in r.vertex_map.iter().enumerate() {
                if let Some(nv) = new {
                    prop_assert!(m.is_vertex_alive(*nv), "old {} -> dead {:?}", old, nv);
                }
            }
        }
        Op::LoopCut(e, cuts, f) => {
            let edges: Vec<EdgeId> = m.edges().collect();
            if edges.is_empty() || nf > 2000 {
                return Ok(());
            }
            let edge = edges[*e as usize % edges.len()];
            let r = loop_cut(m, edge, *cuts, *f).unwrap();
            check(m, "loop_cut")?;
            prop_assert_eq!(m.euler_characteristic(), chi);
            prop_assert_eq!(r.new_vertices.len(), r.ring.len() * *cuts as usize);
            prop_assert_eq!(m.num_faces(), nf + r.new_faces.len());
        }
        Op::Normals => {
            recompute_normals(m);
            check(m, "normals")?;
        }
        Op::Compact => {
            m.compact();
            check(m, "compact")?;
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    #[test]
    fn random_op_sequences(b in base(), ops in prop::collection::vec(op(), 1..5)) {
        let mut m = build(&b);
        check(&m, "build")?;
        for o in &ops {
            apply(&mut m, o)?;
        }
    }

    /// Non-manifold-repaired soups never make an op panic, for every op alone.
    #[test]
    fn soups_never_panic((p, f) in soup(), seed in any::<u64>(), e in any::<u32>()) {
        let base = decorate(Mesh::from_polygons(&p, &f).unwrap());
        for o in [
            Op::Extrude(seed, 0.3),
            Op::Subdivide(2),
            Op::Mirror((seed % 3) as u8, true, 1.0),
            Op::Merge(0.0),
            Op::Merge(1.2),
            Op::LoopCut(e, 2, 0.3),
        ] {
            let mut m = base.clone();
            apply(&mut m, &o)?;
        }
    }
}

#[test]
fn bench_shapes_match_blender_counts() {
    // Small versions of the benchmark cases: the same formulas as cases.json.
    let n = 32u32;
    let mut g = Mesh::grid(n, n, 2.0, 2.0);
    let block: Vec<FaceId> = (8..24)
        .flat_map(|j| (8..24).map(move |i| FaceId::new(j * n + i)))
        .collect();
    extrude_faces(&mut g, &block, 0.2).unwrap();
    let v = ((n + 1) * (n + 1) + 64) as usize;
    assert_eq!(
        (g.num_vertices(), g.num_faces()),
        (v, (n * n + 64) as usize)
    );
}
