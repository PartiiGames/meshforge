//! Wireframe tests: counts, closedness, and vertex positions against
//! Blender's Wireframe modifier on small inputs (its outputs, read back as
//! data; see the module docs).

use super::*;
use crate::attr::{AttrData, AttrDomain, MATERIAL};

include!("blender_data.rs");

fn mesh(pos: &[[f32; 3]], faces: &[&[u32]]) -> Mesh {
    Mesh::from_polygons(pos, faces).unwrap()
}

fn quad() -> Mesh {
    mesh(
        &[
            [-1.0, -1.0, 0.0],
            [1.0, -1.0, 0.0],
            [1.0, 1.0, 0.0],
            [-1.0, 1.0, 0.0],
        ],
        &[&[0, 1, 2, 3]],
    )
}

fn tri() -> Mesh {
    mesh(
        &[[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 0.5, 0.0]],
        &[&[0, 1, 2]],
    )
}

fn fold() -> Mesh {
    mesh(
        &[
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
        ],
        &[&[0, 1, 2, 3], &[1, 4, 5, 2]],
    )
}

fn rect() -> Mesh {
    mesh(
        &[
            [0.0, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [2.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
        ],
        &[&[0, 1, 2, 3]],
    )
}

fn two() -> Mesh {
    mesh(
        &[
            [0.0, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [2.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
            [3.0, 0.0, 0.0],
            [3.0, 1.0, 0.0],
        ],
        &[&[0, 1, 2, 3], &[1, 4, 5, 2]],
    )
}

fn pent() -> Mesh {
    mesh(
        &[
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.5, 1.0, 0.0],
            [0.5, 1.8, 0.0],
            [-0.5, 1.0, 0.0],
        ],
        &[&[0, 1, 2, 3, 4]],
    )
}

/// A grid of n x n quads over [-1, 1]^2.
fn grid(n: u32) -> Mesh {
    let mut pos = Vec::new();
    for j in 0..=n {
        for i in 0..=n {
            pos.push([
                -1.0 + 2.0 * i as f32 / n as f32,
                -1.0 + 2.0 * j as f32 / n as f32,
                0.0,
            ]);
        }
    }
    let w = n + 1;
    let mut faces = Vec::new();
    for j in 0..n {
        for i in 0..n {
            let v = j * w + i;
            faces.push(vec![v, v + 1, v + 1 + w, v + w]);
        }
    }
    let f: Vec<&[u32]> = faces.iter().map(|x| x.as_slice()).collect();
    mesh(&pos, &f)
}

fn opts(t: f32) -> WireframeOptions {
    WireframeOptions {
        thickness: t,
        ..Default::default()
    }
}

/// Runs the wireframe and checks the prediction, validity and orientation.
fn wire(mut m: Mesh, o: WireframeOptions) -> Mesh {
    let p = predict_wireframe_faces(&m, o.boundary, o.replace_original);
    wireframe(&mut m, &o).unwrap();
    assert_eq!(m.num_faces(), p, "prediction");
    m.validate().unwrap();
    m
}

/// Same vertex set as Blender's (each matched within 2e-4, one to one) and
/// the same face count.
fn same_as_blender(m: &Mesh, (want, faces): (&[[f32; 3]], usize), what: &str) {
    assert_eq!(m.num_faces(), faces, "{what}: faces");
    let got: Vec<[f32; 3]> = m.vertices().map(|v| m.position(v)).collect();
    assert_eq!(got.len(), want.len(), "{what}: vertices");
    let mut taken = vec![false; got.len()];
    for w in want {
        let i = (0..got.len())
            .filter(|&i| !taken[i])
            .find(|&i| (0..3).all(|k| (got[i][k] - w[k]).abs() < 2e-4))
            .unwrap_or_else(|| panic!("{what}: no vertex at {w:?}; ours {got:?}"));
        taken[i] = true;
    }
}

#[test]
fn quads_match_blender() {
    same_as_blender(&wire(quad(), opts(0.2)), Q_T02, "quad");
    let o = |f: &dyn Fn(&mut WireframeOptions)| {
        let mut o = opts(0.2);
        f(&mut o);
        o
    };
    same_as_blender(
        &wire(quad(), o(&|o| o.offset = 1.0)),
        Q_T02_OFF1,
        "offset 1",
    );
    same_as_blender(
        &wire(quad(), o(&|o| o.offset = -1.0)),
        Q_T02_OFFM1,
        "offset -1",
    );
    same_as_blender(
        &wire(quad(), o(&|o| o.boundary = true)),
        Q_T02_B,
        "boundary",
    );
    same_as_blender(
        &wire(quad(), o(&|o| o.replace_original = false)),
        Q_T02_KEEP,
        "keep",
    );
    same_as_blender(
        &wire(quad(), o(&|o| o.even_thickness = false)),
        Q_T02_NOEVEN,
        "not even",
    );
    same_as_blender(
        &wire(quad(), o(&|o| o.relative_thickness = true)),
        Q_T02_REL,
        "relative",
    );
}

#[test]
fn corners_folds_and_ngons_match_blender() {
    let b = |even: bool| WireframeOptions {
        thickness: 0.1,
        even_thickness: even,
        boundary: true,
        ..Default::default()
    };
    same_as_blender(&wire(tri(), b(true)), TRI_EVEN1, "tri even");
    same_as_blender(&wire(tri(), b(false)), TRI_EVEN0, "tri");
    same_as_blender(&wire(fold(), b(true)), L_EVEN1, "fold even");
    same_as_blender(&wire(fold(), b(false)), L_EVEN0, "fold");
    same_as_blender(&wire(two(), b(true)), TWO_B, "two quads");
    same_as_blender(&wire(pent(), b(true)), PENT_B, "pentagon");
    let rel = |even: bool, boundary: bool| WireframeOptions {
        relative_thickness: true,
        boundary,
        ..b(even)
    };
    same_as_blender(&wire(rect(), rel(true, true)), RECT_REL, "rect relative");
    same_as_blender(
        &wire(rect(), rel(false, true)),
        RECT_REL_NOEVEN,
        "rect relative",
    );
    same_as_blender(&wire(two(), rel(true, true)), TWO_REL, "two relative");
    same_as_blender(
        &wire(pent(), rel(true, false)),
        PENT_REL,
        "pentagon relative",
    );
    let off = |o: f32, even: bool| WireframeOptions {
        offset: o,
        ..b(even)
    };
    same_as_blender(&wire(fold(), off(1.0, true)), L_OFF1_B, "fold offset 1");
    same_as_blender(
        &wire(fold(), off(0.5, false)),
        L_OFFH_B_NOEVEN,
        "fold offset 0.5",
    );
}

#[test]
fn counts_match_blender_and_closed_inputs_stay_closed() {
    // Blender 5.0.1: (verts, faces) for boundary off/on x replace on/off.
    for (m, name, want) in [
        (grid(3), "grid3", [(68, 72), (84, 81), (80, 96), (96, 105)]),
        (
            Mesh::cube(2.0),
            "cube",
            [(40, 48), (48, 54), (40, 48), (48, 54)],
        ),
    ] {
        let mut k = 0;
        for boundary in [false, true] {
            for replace_original in [true, false] {
                let o = WireframeOptions {
                    thickness: 0.1,
                    boundary,
                    replace_original,
                    ..Default::default()
                };
                let w = wire(m.clone(), o);
                assert_eq!(
                    (w.num_vertices(), w.num_faces()),
                    want[k],
                    "{name} boundary {boundary} replace {replace_original}"
                );
                k += 1;
            }
        }
    }
    // A closed input gives a closed, consistently wound shell; so does an
    // open one with boundary.
    let c = wire(Mesh::cube(2.0), opts(0.1));
    assert!(c.boundary_loops().is_empty());
    assert!(crate::ops::signed_volume(&c) > 0.0);
    let s = wire(Mesh::uv_sphere(1.0, 16, 8), opts(0.05));
    assert!(s.boundary_loops().is_empty());
    let g = wire(
        grid(4),
        WireframeOptions {
            boundary: true,
            ..opts(0.05)
        },
    );
    assert!(g.boundary_loops().is_empty());
    assert!(crate::ops::signed_volume(&g) > 0.0);
    // Without boundary an open input's border struts stay open.
    assert!(!wire(grid(4), opts(0.05)).boundary_loops().is_empty());
}

#[test]
fn layers_follow_their_sources() {
    let mut m = two();
    m.set_attr(AttrDomain::Face, MATERIAL, AttrData::I32(vec![3, 7]))
        .unwrap();
    m.set_attr(
        AttrDomain::Vertex,
        "w",
        AttrData::F32(vec![0.0, 1.0, 2.0, 3.0, 4.0, 5.0]),
    )
    .unwrap();
    let w = wire(
        m,
        WireframeOptions {
            boundary: true,
            ..opts(0.1)
        },
    );
    let Some(AttrData::I32(mat)) = w.attr(AttrDomain::Face, MATERIAL) else {
        panic!("material layer kept");
    };
    let Some(AttrData::F32(x)) = w.attr(AttrDomain::Vertex, "w") else {
        panic!("vertex layer kept");
    };
    // Each strut face takes its source face's material; each new vertex its
    // input vertex's value (the right half's struts sit at x >= 2).
    for f in w.faces() {
        let right = w.face_vertices(f).all(|v| w.position(v)[0] > 1.9);
        let left = w.face_vertices(f).all(|v| w.position(v)[0] < 2.1);
        let m = mat[f.index()];
        assert!(m == 3 || m == 7);
        if right && !left {
            assert_eq!(m, 7);
        }
    }
    for v in w.vertices() {
        let p = w.position(v);
        let want = [
            [0.0, 0.0],
            [2.0, 0.0],
            [2.0, 1.0],
            [0.0, 1.0],
            [3.0, 0.0],
            [3.0, 1.0],
        ]
        .iter()
        .enumerate()
        .min_by(|a, b| {
            let d = |q: &[f32; 2]| (q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2);
            d(a.1).total_cmp(&d(b.1))
        })
        .unwrap()
        .0 as f32;
        assert_eq!(x[v.index()], want, "vertex at {p:?}");
    }
}

#[test]
fn bad_options_and_tombstones() {
    let mut m = quad();
    assert_eq!(
        wireframe(&mut m, &opts(0.0)),
        Err(WireframeError::BadThickness(0.0))
    );
    let o = WireframeOptions {
        offset: 1.5,
        ..opts(0.1)
    };
    assert_eq!(wireframe(&mut m, &o), Err(WireframeError::BadOffset(1.5)));
    assert_eq!(m, quad(), "unchanged on refusal");
    // A mesh with a deleted face is compacted first.
    let mut g = grid(2);
    g.delete_face(crate::FaceId(0), true).unwrap();
    let p = predict_wireframe_faces(&g, false, true);
    let r = wireframe(&mut g, &opts(0.05)).unwrap();
    assert!(r.remap.is_some());
    assert_eq!(g.num_faces(), p);
    assert_eq!(p, 2 * 3 * 4);
    g.validate().unwrap();
    // No faces: nothing to do.
    let mut e = Mesh::new();
    e.add_vertex([0.0; 3]);
    let r = wireframe(&mut e, &opts(0.1)).unwrap();
    assert_eq!(r.strut_faces, 0);
    assert_eq!(e.num_vertices(), 1);
}

#[test]
fn sliver_corners_are_capped() {
    // A sliver triangle (a 0.06 degree corner): the even inset would be
    // ~1900 half-thicknesses; it is capped at MAX_EVEN_INSET, and nothing
    // jumps as the corner closes further.
    let t = 0.02;
    for &tip in &[1e-3f32, 1e-5, 1e-7, 0.0] {
        let m = mesh(
            &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, tip, 0.0]],
            &[&[0, 1, 2]],
        );
        for even in [true, false] {
            let o = WireframeOptions {
                thickness: t,
                even_thickness: even,
                ..Default::default()
            };
            let w = wire(m.clone(), o);
            for v in w.vertices() {
                let p = w.position(v);
                assert!(p.iter().all(|x| x.is_finite()), "tip {tip}: {p:?}");
                // Every new vertex stays within the cap of an input vertex.
                let near = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, tip, 0.0]]
                    .iter()
                    .map(|q| length(sub(p, *q)))
                    .fold(f32::MAX, f32::min);
                assert!(
                    near <= MAX_EVEN_INSET * t / 2.0 + t,
                    "tip {tip}, even {even}: {near}"
                );
            }
        }
    }
}

#[test]
fn zero_area_faces_keep_the_count() {
    // A quad next to a zero-area triangle (three collinear points along
    // its edge's line): flat struts, finite positions, exact count.
    let m = mesh(
        &[
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
            [2.0, 0.0, 0.0],
        ],
        &[&[0, 1, 2, 3], &[1, 0, 4]],
    );
    for boundary in [false, true] {
        let o = WireframeOptions {
            boundary,
            ..Default::default()
        };
        let w = wire(m.clone(), o);
        assert_eq!(
            w.num_faces(),
            2 * 7 + if boundary { 2 * 5 } else { 0 },
            "boundary {boundary}"
        );
        assert!(w
            .positions()
            .iter()
            .all(|p| p.iter().all(|x| x.is_finite())));
    }
}
