//! `ops::sweep` on arbitrary profiles and paths must never panic: it either
//! returns an error or a closed, valid, NaN-free mesh (capped or closed path).
#![no_main]

use libfuzzer_sys::fuzz_target;
use meshforge::ops::sweep::{sweep, SweepOptions, TightTurns};

fn coord(it: &mut impl Iterator<Item = u8>) -> f32 {
    let b = it.next().unwrap_or(0);
    if b == 0xff {
        let w = [
            it.next().unwrap_or(0),
            it.next().unwrap_or(0),
            it.next().unwrap_or(0),
            it.next().unwrap_or(0),
        ];
        f32::from_le_bytes(w)
    } else {
        (b as f32 - 127.0) / 32.0
    }
}

fuzz_target!(|data: &[u8]| {
    let mut it = data.iter().copied();
    let flags = it.next().unwrap_or(0);
    let np = 3 + it.next().unwrap_or(0) as usize % 12;
    let profile: Vec<[f32; 2]> = (0..np).map(|_| [coord(&mut it), coord(&mut it)]).collect();
    let nq = 1 + it.next().unwrap_or(0) as usize % 16;
    let path: Vec<[f32; 3]> = (0..nq)
        .map(|_| [coord(&mut it), coord(&mut it), coord(&mut it)])
        .collect();
    let mut o = SweepOptions::new(&profile, &path);
    o.closed = flags & 1 != 0;
    o.smooth = (flags >> 1) as u32 % 5;
    o.tight_turns = if flags & 0x10 != 0 {
        TightTurns::Warn
    } else {
        TightTurns::Clamp
    };
    o.twist_deg = if flags & 0x20 != 0 { 360.0 } else { 0.0 };
    if !o.closed && flags & 0x40 != 0 {
        o.scale = [1.0, 0.25];
    }
    o.caps = flags & 0x80 == 0;
    if let Ok(r) = sweep(&o) {
        assert!(r.mesh.validate().is_ok());
        for v in r.mesh.vertices() {
            assert!(r.mesh.position(v).iter().all(|x| x.is_finite()));
        }
        if o.caps || r.closed {
            assert!(r.mesh.boundary_loops().is_empty());
        }
    }
});
