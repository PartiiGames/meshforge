//! Chains of extrude, inset, edge bevel and vertex bevel on small
//! primitives (open and closed), on arbitrary selections and parameters.
//! Checks after every op: the mesh validates and is NaN-free; topology is
//! preserved (Euler characteristic unchanged, a closed mesh stays closed);
//! the bevel face predictors the budget uses are upper bounds; bevel never
//! reports an internal error; inset errors leave a mesh we discard.
#![no_main]

mod common;

use common::{any_primitive, check_mesh, is_closed, subset, transform, Bytes};
use libfuzzer_sys::fuzz_target;
use meshforge::ops::{
    bevel_edges, bevel_vertices, extrude_faces, inset_faces, predict_bevel_edge_faces,
    predict_bevel_vertex_faces, BevelError, BevelOptions, WidthMode,
};
use meshforge::{EdgeId, FaceId, VertId};

const MAX_FACES: usize = 20_000;
/// Bevels predicted to make more faces are skipped: bevel builds roughly
/// 20k faces/s, so a 300k-face result alone runs past the 10 s timeout.
const MAX_OUT: usize = 60_000;

fuzz_target!(|data: &[u8]| {
    let mut b = Bytes::new(data);
    let mut m = any_primitive(&mut b);
    if b.bool() {
        transform(&mut m, &mut b);
    }
    check_mesh(&m, "primitive");
    let steps = 1 + b.below(5);
    for step in 0..steps {
        if m.num_faces() > MAX_FACES {
            return;
        }
        let euler = m.euler_characteristic();
        let closed = is_closed(&m);
        let faces: Vec<FaceId> = m.faces().collect();
        let kind = b.u8() % 4;
        let what = format!(
            "step {step} ({})",
            ["extrude", "inset", "bevel_edges", "bevel_vertices"][kind as usize]
        );
        match kind {
            0 => {
                let sel: Vec<FaceId> = subset(&mut b, faces.len())
                    .into_iter()
                    .map(|i| faces[i])
                    .collect();
                let d = b.finite_in(-1.0, 1.0); // the command layer rejects non-finite values
                let before = m.num_faces();
                match extrude_faces(&mut m, &sel, d) {
                    Ok(r) => assert_eq!(
                        m.num_faces(),
                        before + r.side_faces.len(),
                        "{what}: extrude face count"
                    ),
                    Err(e) => panic!("{what}: extrude of live faces failed: {e:?}"),
                }
            }
            1 => {
                let sel: Vec<FaceId> = subset(&mut b, faces.len())
                    .into_iter()
                    .map(|i| faces[i])
                    .collect();
                let (t, d, ind) = (b.finite_in(0.0, 0.5), b.finite_in(-0.5, 0.5), b.bool());
                let mut work = m.clone();
                if inset_faces(&mut work, &sel, t, d, ind).is_ok() {
                    m = work;
                }
            }
            k => {
                let width = b.f32_in(0.0, 0.6);
                let segments = 1 + b.below(8) as u32;
                let profile = b.f32_in(0.0, 1.0);
                let opts = BevelOptions {
                    width_mode: [
                        WidthMode::Offset,
                        WidthMode::Width,
                        WidthMode::Depth,
                        WidthMode::Percent,
                    ][b.below(4)],
                    clamp_overlap: b.u8() & 3 != 0,
                    harden_normals: b.bool(),
                };
                let faces_before = m.num_faces();
                let (r, bound) = if k == 2 {
                    let all: Vec<EdgeId> = m.edges().collect();
                    let sel: Vec<EdgeId> = subset(&mut b, all.len())
                        .into_iter()
                        .map(|i| all[i])
                        .collect();
                    let bound = predict_bevel_edge_faces(faces_before, sel.len(), segments);
                    if bound > MAX_OUT {
                        return;
                    }
                    (
                        bevel_edges(&mut m, &sel, width, segments, profile, &opts),
                        bound,
                    )
                } else {
                    let all: Vec<VertId> = m.vertices().collect();
                    let sel: Vec<VertId> = subset(&mut b, all.len())
                        .into_iter()
                        .map(|i| all[i])
                        .collect();
                    let inc: usize = sel.iter().map(|&v| m.valence(v)).sum();
                    let bound = predict_bevel_vertex_faces(faces_before, sel.len(), inc, segments);
                    if bound > MAX_OUT {
                        return;
                    }
                    (
                        bevel_vertices(&mut m, &sel, width, segments, profile, &opts),
                        bound,
                    )
                };
                match r {
                    Ok(_) => assert!(
                        m.num_faces() <= bound,
                        "{what}: bevel made {} faces, predicted at most {bound}",
                        m.num_faces()
                    ),
                    Err(BevelError::Internal(s)) => panic!("{what}: internal bevel error: {s}"),
                    Err(_) => {}
                }
            }
        }
        check_mesh(&m, &what);
        assert_eq!(
            m.euler_characteristic(),
            euler,
            "{what}: Euler characteristic changed"
        );
        if closed {
            assert!(is_closed(&m), "{what}: closed mesh got boundary edges");
        }
    }
});
