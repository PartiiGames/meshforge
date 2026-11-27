//! auto_weights on the CC0 MakeHuman base body (testdata/cc0/makehuman).
//! Numeric only: nothing here renders or exports the (nude) body.

mod common;
use common::*;
use modelii::weights::{auto_weights_with, AutoWeightsOptions, TriMeshRef};

#[test]
fn cc0_body_tiers_basic() {
    for tier in ["phone", "game"] {
        let b = cc0_body(tier);
        let idx = flat(&b.tris);
        let mesh = TriMeshRef::new(&b.positions, &idx);
        let out = auto_weights_with(&mesh, &b.skel, &AutoWeightsOptions::default()).unwrap();
        check_rows(&out.weights, b.skel.len());
        eprintln!(
            "cc0 {tier}: {} verts, unattached {} ({:.1}%), negative {}, total {:.1} ms {:?} {:?}",
            b.positions.len(),
            out.report.unattached_vertices,
            100.0 * out.report.unattached_vertices as f32 / b.positions.len() as f32,
            out.report.negative_clamped,
            out.report.total_ms(),
            out.report.timings_ms,
            out.report.warnings,
        );
    }
}
