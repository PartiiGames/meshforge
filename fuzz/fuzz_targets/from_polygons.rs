//! `Mesh::from_polygons` on arbitrary input must never panic: it either
//! returns an error or a mesh that passes `validate()`.
#![no_main]

use libfuzzer_sys::fuzz_target;
use meshforge::Mesh;

fuzz_target!(|data: &[u8]| {
    let mut it = data.iter().copied();
    let n = it.next().unwrap_or(0) as usize % 48;
    let mut positions = Vec::with_capacity(n);
    for _ in 0..n {
        let tag = it.next().unwrap_or(0);
        let p = if tag == 0xff {
            // Occasionally raw f32 bits (NaN/inf exercise the error path).
            let mut c = [0f32; 3];
            for x in &mut c {
                let b = [
                    it.next().unwrap_or(0),
                    it.next().unwrap_or(0),
                    it.next().unwrap_or(0),
                    it.next().unwrap_or(0),
                ];
                *x = f32::from_le_bytes(b);
            }
            c
        } else {
            [
                (tag & 3) as f32,
                ((tag >> 2) & 3) as f32,
                ((tag >> 4) & 3) as f32,
            ]
        };
        positions.push(p);
    }
    let mut faces: Vec<Vec<u32>> = Vec::new();
    while let Some(len) = it.next() {
        let len = len as usize % 9;
        let f: Vec<u32> = (0..len)
            .map(|_| it.next().unwrap_or(0) as u32 % (n as u32 + 2))
            .collect();
        faces.push(f);
    }
    if let Ok((m, r)) = Mesh::from_polygons_with_report(&positions, &faces) {
        if let Err(e) = m.validate() {
            panic!("invalid mesh: {e:?}");
        }
        assert_eq!(m.num_faces() + r.dropped_faces.len(), faces.len());
        let _ = m.to_triangles();
        let _ = m.vertex_normals();
        let _ = m.shells();
        let _ = m.boundary_loops();
    }
});
