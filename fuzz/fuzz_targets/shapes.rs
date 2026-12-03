//! Shape builders (`revolve` on arbitrary profiles, `loft` on arbitrary
//! sections, tilted or mirrored) must never panic: they return an error, or a mesh that validates, has finite
//! positions, matches the face prediction, and is closed (no boundary or
//! non-manifold edges) whenever they say so.
#![no_main]

use libfuzzer_sys::fuzz_target;
use meshforge::ops::{
    loft, predict_loft_faces, predict_revolve_faces, revolve, LoftOptions, LoftSection,
    RevolveAxis, RevolveOptions,
};
use meshforge::Mesh;

fn check(m: &Mesh, closed: bool) {
    if let Err(e) = m.validate() {
        panic!("invalid mesh: {e:?}");
    }
    assert!(m.positions().iter().flatten().all(|x| x.is_finite()));
    if closed {
        assert!(m.edges().all(|e| !m.is_boundary_edge(e)), "open edge");
    }
}

fn fuzz_loft(flags: u8, it: &mut impl Iterator<Item = u8>) {
    let ns = it.next().unwrap_or(0) as usize % 6;
    let mut secs = Vec::with_capacity(ns);
    for k in 0..ns {
        let n = it.next().unwrap_or(0) as usize % 12;
        let points: Vec<[f32; 2]> = (0..n)
            .map(|_| {
                let (a, b) = (it.next().unwrap_or(0), it.next().unwrap_or(0));
                [(a % 16) as f32 * 0.1 - 0.8, (b % 16) as f32 * 0.1 - 0.8]
            })
            .collect();
        let s = it.next().unwrap_or(0);
        let mut sec = LoftSection::at_height(
            points,
            k as f32 * (s % 4) as f32 * 0.5,
            (s >> 2) as f32 * 0.05,
        );
        let t = it.next().unwrap_or(0);
        // A tilt (rotation about X) now and then.
        let (sn, cs) = (t as f32 * 0.05).sin_cos();
        if t & 1 == 1 {
            sec.linear = [
                [sec.linear[0][0], 0.0, 0.0],
                [0.0, cs, -sn * sec.linear[2][2]],
                [0.0, sn, cs * sec.linear[2][2]],
            ];
        }
        secs.push(sec);
    }
    let opts = LoftOptions {
        caps: flags & 2 != 0,
    };
    let counts: Vec<usize> = secs.iter().map(|s| s.points.len()).collect();
    let pred = predict_loft_faces(&counts, opts);
    match loft(&secs, opts) {
        Ok(o) => {
            check(&o.mesh, o.closed);
            assert_eq!(pred, Some(o.mesh.num_faces() as u64));
        }
        Err(e) => assert!(!e.hint.is_empty()),
    }
}

fuzz_target!(|data: &[u8]| {
    let mut it = data.iter().copied();
    let flags = it.next().unwrap_or(0);
    if flags & 128 != 0 {
        fuzz_loft(flags, &mut it);
        return;
    }
    let n = it.next().unwrap_or(0) as usize % 24;
    let mut prof = Vec::with_capacity(n);
    for _ in 0..n {
        let (a, b) = (it.next().unwrap_or(0), it.next().unwrap_or(0));
        // Coarse grid (exact duplicates and axis points are common), with
        // the odd raw value (negative, huge).
        let r = if a == 0xff {
            -1.0
        } else {
            (a % 16) as f32 * 0.1
        };
        let y = if b == 0xff {
            1e30
        } else {
            (b % 32) as f32 * 0.1
        };
        prof.push([r, y]);
    }
    let opts = RevolveOptions {
        segments: 1 + (it.next().unwrap_or(0) % 40) as u32,
        angle_deg: if flags & 1 != 0 {
            360.0
        } else {
            1.0 + it.next().unwrap_or(0) as f32 * 1.5
        },
        axis: [RevolveAxis::X, RevolveAxis::Y, RevolveAxis::Z][(flags >> 1) as usize % 3],
        closed: flags & 8 != 0,
        caps: flags & 16 != 0,
        sharp: (flags & 32 != 0).then(|| vec![0, n / 2]),
    };
    let pred = predict_revolve_faces(&prof, &opts);
    match revolve(&prof, &opts) {
        Ok(o) => {
            check(&o.mesh, o.closed);
            assert_eq!(pred, Some(o.mesh.num_faces() as u64));
        }
        Err(e) => assert!(!e.hint.is_empty()),
    }
});
