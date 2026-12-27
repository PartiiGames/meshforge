use super::*;
use crate::attr::{AttrDomain, UV0};
use crate::skin::{Influence, SkinWeights};

/// An `nx` x `ny` grid in the XY plane facing +Z with `uv0 = (x, y)`,
/// `x = xs(i, j)`; vertex `j * (nx + 1) + i`.
fn grid(nx: u32, ny: u32, tri: bool, xs: impl Fn(u32, u32) -> f32) -> Mesh {
    let k = nx + 1;
    let mut pos = Vec::new();
    for j in 0..=ny {
        for i in 0..k {
            pos.push([xs(i, j), j as f32, 0.0]);
        }
    }
    let mut fs: Vec<Vec<u32>> = Vec::new();
    for j in 0..ny {
        for i in 0..nx {
            let q = [
                j * k + i,
                j * k + i + 1,
                (j + 1) * k + i + 1,
                (j + 1) * k + i,
            ];
            if tri {
                fs.push(vec![q[0], q[1], q[2]]);
                fs.push(vec![q[0], q[2], q[3]]);
            } else {
                fs.push(q.to_vec());
            }
        }
    }
    let mut m = Mesh::from_polygons(&pos, &fs).unwrap();
    let uv: Vec<[f32; 2]> = (0..m.halfedge_slots() as u32)
        .map(|h| {
            let p = m.position(m.from_vertex(HalfEdgeId(h)));
            [p[0], p[1]]
        })
        .collect();
    m.set_attr(AttrDomain::Corner, UV0, AttrData::Vec2(uv))
        .unwrap();
    m
}

fn path(m: &Mesh, vs: &[u32]) -> Vec<HalfEdgeId> {
    vs.windows(2)
        .map(|w| m.find_halfedge(VertId(w[0]), VertId(w[1])).unwrap())
        .collect()
}

fn slide(m: &mut Mesh, vs: &[u32], o: EdgeSlideOptions) -> SlideResult {
    let hs = path(m, vs);
    let r = edge_slide(m, &hs, &o).unwrap();
    m.validate().unwrap();
    r
}

const X: Option<Vec3> = Some([1.0, 0.0, 0.0]);

fn xy(m: &Mesh, v: u32) -> [f32; 2] {
    let p = m.position(VertId(v));
    [p[0], p[1]]
}

/// Every corner's UV is its vertex's position: nothing swam.
fn uvs_stay(m: &Mesh) {
    let uv = m.attr(AttrDomain::Corner, UV0).unwrap().as_vec2().unwrap();
    for f in m.faces() {
        for h in m.face_halfedges(f) {
            let (p, u) = (xy(m, m.from_vertex(h).0), uv[h.index()]);
            assert!(
                (p[0] - u[0]).abs() < 1e-5 && (p[1] - u[1]).abs() < 1e-5,
                "corner {h:?}: {p:?} vs {u:?}"
            );
        }
    }
}

fn near(a: [f32; 2], b: [f32; 2]) {
    assert!(
        (a[0] - b[0]).abs() < 1e-5 && (a[1] - b[1]).abs() < 1e-5,
        "{a:?} vs {b:?}"
    );
}

const COL: [u32; 4] = [2, 7, 12, 17];

#[test]
fn factor_sides_and_clamp() {
    let o = |factor, clamp| EdgeSlideOptions {
        factor,
        clamp,
        toward: X,
        ..Default::default()
    };
    for (f, clamp, x) in [
        (0.5, true, 2.5),
        (-0.5, true, 1.5),
        (1.5, true, 3.0),
        (1.5, false, 3.5),
        (-2.0, true, 1.0),
    ] {
        let mut m = grid(4, 3, false, |i, _| i as f32);
        let r = slide(&mut m, &COL, o(f, clamp));
        assert_eq!((r.moved.len(), r.chains, r.fixed), (4, 1, 0));
        for (j, &v) in COL.iter().enumerate() {
            near(xy(&m, v), [x, j as f32]);
        }
        uvs_stay(&m);
    }
    // Without `toward`, positive is left of the first edge: walking +Y, -X.
    let mut m = grid(4, 3, false, |i, _| i as f32);
    slide(
        &mut m,
        &COL,
        EdgeSlideOptions {
            factor: 0.5,
            ..Default::default()
        },
    );
    near(xy(&m, 7), [1.5, 1.0]);
}

/// Measured on Blender 5.0.1 (transform.edge_slide, use_even / flipped).
#[test]
fn even_follows_one_neighbour_loop() {
    let xs = |i: u32, j: u32| {
        i as f32
            + match i {
                4 => 0.4 * j as f32,
                3 => 0.2 * j as f32,
                1 => -0.1 * j as f32,
                _ => 0.0,
            }
    };
    for (f, flip, want) in [
        (0.5, false, [2.5, 2.7, 2.9, 3.1]),
        (-0.5, false, [1.5, 1.7, 1.9, 2.1]),
        (0.5, true, [2.5, 2.4, 2.3, 2.2]),
        (-0.5, true, [1.5, 1.4, 1.3, 1.2]),
    ] {
        let mut m = grid(4, 3, false, xs);
        let o = EdgeSlideOptions {
            factor: f,
            even: true,
            flip,
            toward: X,
            ..Default::default()
        };
        slide(&mut m, &COL, o);
        for (j, &v) in COL.iter().enumerate() {
            near(xy(&m, v), [want[j], j as f32]);
        }
        uvs_stay(&m);
    }
}

/// Measured on Blender 5.0.1: triangles, chain ends and an L corner.
#[test]
fn triangles_ends_and_corners() {
    let o = |factor| EdgeSlideOptions {
        factor,
        toward: X,
        ..Default::default()
    };
    let mut m = grid(4, 3, true, |i, _| i as f32);
    slide(&mut m, &COL, o(0.5));
    for (v, p) in COL
        .into_iter()
        .zip([[2.5, 0.5], [2.5, 1.25], [2.5, 2.25], [2.5, 3.0]])
    {
        near(xy(&m, v), p);
    }
    uvs_stay(&m);
    let mut m = grid(4, 3, true, |i, _| i as f32);
    slide(&mut m, &COL, o(-0.5));
    for (v, p) in COL
        .into_iter()
        .zip([[1.5, 0.0], [1.5, 0.75], [1.5, 1.75], [1.5, 2.5]])
    {
        near(xy(&m, v), p);
    }
    uvs_stay(&m);
    // A chain that ends inside the mesh.
    let mut m = grid(4, 3, false, |i, _| i as f32);
    slide(&mut m, &COL[..3], o(0.5));
    near(xy(&m, 12), [2.5, 2.0]);
    near(xy(&m, 17), [2.0, 3.0]);
    // An L: inwards to the opposite corner, outwards to the offset corner.
    for (f, want) in [
        (0.5, [[2.5, 0.0], [2.5, 0.5], [3.0, 0.5], [4.0, 0.5]]),
        (-0.5, [[1.5, 0.0], [1.5, 1.5], [3.0, 1.5], [4.0, 1.5]]),
    ] {
        let mut m = grid(4, 3, false, |i, _| i as f32);
        let l = [2, 7, 8, 9];
        slide(&mut m, &l, o(f));
        for (v, p) in l.into_iter().zip(want) {
            near(xy(&m, v), p);
        }
        uvs_stay(&m);
    }
}

#[test]
fn closed_loops_borders_and_refusals() {
    // A closed ring round a cylinder with a loop cut in its middle.
    let mut m = Mesh::cylinder(1.0, 2.0, 8, false);
    let e = m.find_halfedge(VertId(0), VertId(8)).unwrap().edge();
    let ring = crate::ops::loop_cut(&mut m, e, 1, 0.5).unwrap();
    let hs: Vec<HalfEdgeId> = ring.loop_edges.iter().map(|e| e.halfedge(0)).collect();
    let o = EdgeSlideOptions {
        factor: 0.5,
        toward: Some([0.0, 1.0, 0.0]),
        ..Default::default()
    };
    let r = edge_slide(&mut m, &hs, &o).unwrap();
    assert_eq!((r.moved.len(), r.chains), (8, 1));
    for v in &r.moved {
        assert!((m.position(*v)[1] - 0.5).abs() < 1e-6);
    }
    // An open border slides inwards only.
    let mut m = grid(4, 3, false, |i, _| i as f32);
    let left = [0, 5, 10, 15];
    let o = EdgeSlideOptions {
        factor: 0.5,
        ..Default::default()
    };
    slide(&mut m, &left, o);
    near(xy(&m, 5), [0.5, 1.0]);
    let r = slide(&mut m, &left, EdgeSlideOptions { factor: -0.5, ..o });
    assert_eq!((r.moved.len(), r.fixed), (0, 4));
    // Crossing chains, dead handles and bad numbers change nothing.
    let before = m.clone();
    let mut hs = path(&m, &COL);
    hs.extend(path(&m, &[6, 7, 8]));
    assert_eq!(
        edge_slide(&mut m, &hs, &o),
        Err(SlideError::Branch(VertId(7)))
    );
    assert_eq!(edge_slide(&mut m, &[], &o), Err(SlideError::Empty));
    assert_eq!(
        edge_slide(&mut m, &[HalfEdgeId(9999)], &o),
        Err(SlideError::DeadElement)
    );
    let bad = EdgeSlideOptions {
        toward: Some([0.0; 3]),
        ..o
    };
    assert_eq!(
        edge_slide(&mut m, &hs[..1], &bad),
        Err(SlideError::NotFinite)
    );
    assert_eq!(m, before);
}

/// The slid edge is a UV seam: each side goes on in its own mapping.
#[test]
fn a_seam_on_the_chain_keeps_both_sides() {
    let mut m = grid(2, 1, false, |i, _| i as f32);
    // The right face's island is moved and twice as large.
    let hs: Vec<HalfEdgeId> = m.face_halfedges(crate::FaceId(1)).collect();
    let f = |p: [f32; 2]| [10.0 + 2.0 * p[0], 2.0 * p[1]];
    for h in &hs {
        let p = xy(&m, m.from_vertex(*h).0);
        m.attr_mut(AttrDomain::Corner, UV0)
            .unwrap()
            .as_vec2_mut()
            .unwrap()[h.index()] = f(p);
    }
    let o = EdgeSlideOptions {
        factor: 0.5,
        toward: X,
        ..Default::default()
    };
    slide(&mut m, &[1, 4], o);
    let uv = m.attr(AttrDomain::Corner, UV0).unwrap().as_vec2().unwrap();
    for h in m.face_halfedges(crate::FaceId(0)) {
        near(uv[h.index()], xy(&m, m.from_vertex(h).0));
    }
    for h in m.face_halfedges(crate::FaceId(1)) {
        near(uv[h.index()], f(xy(&m, m.from_vertex(h).0)));
    }
}

#[test]
fn vertex_slide_even_clamp_and_weights() {
    let xs = |i: u32, j: u32| i as f32 * if j == 0 { 2.0 } else { 1.0 };
    let base = grid(2, 2, false, xs);
    let t = |v: &[(u32, u32)]| -> Vec<(VertId, VertId)> {
        v.iter().map(|&(a, b)| (VertId(a), VertId(b))).collect()
    };
    let mut m = base.clone();
    let mut w = SkinWeights::new(9);
    for v in 0..9 {
        w.set(
            v,
            &[Influence {
                bone: (v / 3) as u16,
                weight: 1.0,
            }],
        )
        .unwrap();
    }
    m.set_skin_weights(w).unwrap();
    let o = VertexSlideOptions {
        factor: 0.25,
        ..Default::default()
    };
    let r = vertex_slide(&mut m, &t(&[(3, 0), (4, 1), (5, 2)]), &o).unwrap();
    m.validate().unwrap();
    assert_eq!(r.moved.len(), 3);
    near(xy(&m, 4), [1.25, 0.75]);
    let i = m.skin_weights().unwrap().get(4).to_vec();
    assert_eq!(i.len(), 2);
    assert!((i[0].weight - 0.75).abs() < 1e-6 && i[0].bone == 1);
    // Even: every vertex by the first one's distance.
    let mut m = base.clone();
    let e = VertexSlideOptions { even: true, ..o };
    vertex_slide(&mut m, &t(&[(3, 0), (5, 2)]), &e).unwrap();
    let d = crate::math::length(crate::math::sub(
        m.position(VertId(5)),
        base.position(VertId(5)),
    ));
    assert!((d - 0.25).abs() < 1e-6, "{d}");
    // Clamp off: past the end, and backwards.
    let mut m = base.clone();
    let c = VertexSlideOptions {
        factor: -0.5,
        clamp: false,
        ..o
    };
    vertex_slide(&mut m, &t(&[(4, 3)]), &c).unwrap();
    near(xy(&m, 4), [1.5, 1.0]);
    let mut m = base.clone();
    let c = VertexSlideOptions { factor: -0.5, ..o };
    assert!(vertex_slide(&mut m, &t(&[(4, 3)]), &c)
        .unwrap()
        .moved
        .is_empty());
    assert_eq!(m, base);
    // Refusals.
    let r = vertex_slide(&mut m, &t(&[(4, 8)]), &o);
    assert_eq!(r, Err(SlideError::NotAdjacent(VertId(4), VertId(8))));
    let r = vertex_slide(&mut m, &t(&[(4, 3), (4, 5)]), &o);
    assert_eq!(r, Err(SlideError::TwoTargets(VertId(4))));
    assert_eq!(m, base);
}

/// Labels are not blended or handed on: a slid vertex keeps its own.
#[test]
fn integer_vertex_layers_stay() {
    let mut m = grid(4, 3, false, |i, _| i as f32);
    let ids: Vec<i32> = (0..m.vertex_slots() as i32).collect();
    m.set_attr(AttrDomain::Vertex, "group", AttrData::I32(ids.clone()))
        .unwrap();
    let o = EdgeSlideOptions {
        factor: 0.8,
        toward: X,
        ..Default::default()
    };
    slide(&mut m, &COL, o);
    vertex_slide(
        &mut m,
        &[(VertId(6), VertId(1))],
        &VertexSlideOptions {
            factor: 0.9,
            ..Default::default()
        },
    )
    .unwrap();
    let got = m.attr(AttrDomain::Vertex, "group").unwrap();
    assert_eq!(got.as_i32().unwrap(), &ids[..]);
}

/// Colours go on straight past a corner like UVs do, but not out of the
/// range the face's corners span.
#[test]
fn colours_stay_in_range() {
    let mut m = grid(4, 3, false, |i, _| i as f32);
    let col: Vec<[f32; 4]> = (0..m.halfedge_slots() as u32)
        .map(|h| {
            let f = m.face(HalfEdgeId(h)).map_or(0, |f| f.0);
            // Another colour ramp in every face: seams everywhere.
            let x = m.position(m.from_vertex(HalfEdgeId(h)))[0] as u32;
            if (x + f) % 2 == 0 {
                [1.0, 0.0, 0.0, 1.0]
            } else {
                [0.0, 1.0, 0.5, 1.0]
            }
        })
        .collect();
    m.set_attr(AttrDomain::Corner, crate::attr::COLOR0, AttrData::Vec4(col))
        .unwrap();
    let o = EdgeSlideOptions {
        factor: 0.6,
        toward: X,
        ..Default::default()
    };
    slide(&mut m, &COL, o);
    uvs_stay(&m);
    let c = m.attr(AttrDomain::Corner, crate::attr::COLOR0).unwrap();
    for x in c.as_vec4().unwrap().iter().flatten() {
        assert!((0.0..=1.0).contains(x), "{x}");
    }
}
