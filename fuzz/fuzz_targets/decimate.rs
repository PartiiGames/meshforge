//! Decimation of small meshes (primitives, jittered, plus arbitrary
//! polygon soups on a coarse grid) to arbitrary targets and options.
//! Checks on success: valid, NaN-free; triangle counts consistent with
//! the report and never above the input; a reached triangle target is met;
//! `max_error` bounds the reported error; locked vertices (and, with
//! `lock_boundary`, boundary vertices) keep their exact positions; closed
//! meshes stay closed and keep their shells; `keep_shells` keeps every
//! shell.
#![no_main]

mod common;

use common::{any_primitive, check_mesh, is_closed, subset, transform, tris, Bytes};
use libfuzzer_sys::fuzz_target;
use meshforge::ops::{decimate, DecimateOptions, DecimateTarget};
use meshforge::{Mesh, VertId};

fn soup(b: &mut Bytes) -> Option<Mesh> {
    let n = 3 + b.below(40);
    let pos: Vec<[f32; 3]> = (0..n)
        .map(|_| {
            [
                b.finite_in(-1.0, 1.0),
                b.finite_in(-1.0, 1.0),
                b.finite_in(-1.0, 1.0),
            ]
        })
        .collect();
    let nf = 1 + b.below(60);
    let faces: Vec<Vec<u32>> = (0..nf)
        .map(|_| (0..3 + b.below(3)).map(|_| b.below(n) as u32).collect())
        .collect();
    Mesh::from_polygons(&pos, &faces).ok()
}

fuzz_target!(|data: &[u8]| {
    let mut b = Bytes::new(data);
    let flags = b.u8();
    let mut m = if flags & 1 != 0 {
        match soup(&mut b) {
            Some(m) => m,
            None => return,
        }
    } else {
        let mut m = any_primitive(&mut b);
        transform(&mut m, &mut b);
        m
    };
    if flags & 2 != 0 {
        let amp = b.finite_in(0.0, 0.1);
        for p in m.positions_mut() {
            for x in p.iter_mut() {
                *x += amp * ((b.u8() as f32) / 255.0 - 0.5);
            }
        }
    }
    check_mesh(&m, "input");
    let target = match b.u8() % 3 {
        0 => DecimateTarget::Ratio(b.f32_in(0.0, 1.0)),
        1 => DecimateTarget::Triangles(b.below(400)),
        _ => DecimateTarget::Error(b.f32_in(0.0, 0.2)),
    };
    let verts: Vec<VertId> = m.vertices().collect();
    let locked: Vec<VertId> = if flags & 4 != 0 {
        subset(&mut b, verts.len())
            .into_iter()
            .map(|i| verts[i])
            .collect()
    } else {
        Vec::new()
    };
    let opts = DecimateOptions {
        feature_angle_deg: (flags & 8 != 0).then(|| b.f32_in(0.0, 180.0)),
        preserve_seams: flags & 16 == 0,
        hausdorff_guard: flags & 32 == 0,
        lock_boundary: flags & 64 != 0,
        keep_shells: flags & 128 != 0,
        max_error: (b.u8() & 1 != 0).then(|| b.f32_in(0.0, 0.1)),
        boundary_weight: b.finite_in(0.0, 1.0),
        locked_vertices: locked.clone(),
        ..Default::default()
    };
    let before = m.clone();
    let closed = is_closed(&m);
    let shells = m.shells().len();
    let r = match decimate(&mut m, target, &opts) {
        Ok(r) => r,
        Err(_) => {
            assert!(m == before, "decimate failed but changed the mesh");
            return;
        }
    };
    check_mesh(&m, "decimated");
    assert_eq!(r.triangles_after, tris(&m), "triangles_after vs mesh");
    assert!(
        r.triangles_after <= r.triangles_before,
        "decimate added triangles"
    );
    // `reached_target` is also set when `max_error` stopped it.
    if let (DecimateTarget::Triangles(_) | DecimateTarget::Ratio(_), None) =
        (target, opts.max_error)
    {
        if r.reached_target {
            assert!(
                r.triangles_after <= r.target_triangles,
                "reached_target but {} > {}",
                r.triangles_after,
                r.target_triangles
            );
        }
    }
    assert!(
        r.max_error.is_finite() && r.max_error >= 0.0,
        "max_error {}",
        r.max_error
    );
    if let Some(e) = opts.max_error {
        if e.is_finite() {
            assert!(
                r.max_error <= e * 1.0001 + 1e-7,
                "error {} over max_error {e}",
                r.max_error
            );
        }
    }
    let kept = |v: VertId, why: &str| {
        let nv = r.vertex_map.get(v.index()).copied().flatten();
        let nv = nv.unwrap_or_else(|| panic!("{why} vertex {} was removed", v.index()));
        assert_eq!(
            m.position(nv),
            before.position(v),
            "{why} vertex {} moved",
            v.index()
        );
    };
    // Isolated vertices are dropped by design (no faces to keep).
    let isolated = |v: VertId| before.vertex_halfedge(v).is_none();
    for &v in locked.iter().filter(|&&v| !isolated(v)) {
        kept(v, "locked");
    }
    if opts.lock_boundary {
        for v in before
            .vertices()
            .filter(|&v| !isolated(v) && before.is_boundary_vertex(v))
        {
            kept(v, "boundary (lock_boundary)");
        }
    }
    if closed {
        assert!(is_closed(&m), "closed input got boundary edges");
    }
    if closed || opts.keep_shells {
        assert_eq!(m.shells().len(), shells, "a shell vanished");
    }
});
