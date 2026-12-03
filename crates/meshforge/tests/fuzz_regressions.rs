//! Regression tests for bugs the fuzz targets (`fuzz/`) found, each built
//! from the minimised input.

use meshforge::{EdgeId, Mesh, VertId};

fn edges(m: &Mesh, pairs: &[(u32, u32)]) -> Vec<EdgeId> {
    m.edges()
        .filter(|&e| {
            let (a, b) = m.edge_vertices(e);
            pairs.iter().any(|&(x, y)| {
                let (x, y) = (VertId::new(x), VertId::new(y));
                (a, b) == (x, y) || (a, b) == (y, x)
            })
        })
        .collect()
}

/// fuzz target `bevel_inset_extrude`: bevelling two opposite edges at the
/// apex of a steep cone opened a hole there (Euler characteristic 2 -> 1).
/// The bevelled edges are nearly parallel, so neither run of kept edges
/// between them got a meeting point, and both kept the apex in their chain.
#[cfg(feature = "bevel")]
#[test]
fn bevel_steep_cone_apex_stays_closed() {
    use meshforge::ops::{bevel_edges, BevelOptions};
    for (segs, pairs) in [
        (16u32, vec![(4u32, 16u32), (12, 16)]),
        (8, vec![(0, 8), (4, 8)]),
    ] {
        for segments in 1..=3 {
            let mut m = Mesh::cone(0.1, 2.0, segs, true);
            let sel = edges(&m, &pairs);
            assert_eq!(sel.len(), 2);
            let r = bevel_edges(
                &mut m,
                &sel,
                0.0375,
                segments,
                0.5,
                &BevelOptions::default(),
            )
            .unwrap();
            assert_eq!(r.bevelled_edges, 2);
            m.validate().unwrap();
            assert!(
                m.boundary_loops().is_empty(),
                "cone {segs}, {segments} segments: hole at the apex"
            );
            assert_eq!(m.euler_characteristic(), 2);
        }
    }
}
