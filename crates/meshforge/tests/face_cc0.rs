//! Mouth refinement on the CC0 MakeHuman head (numbers only; no image or
//! file is written). The hlab heads are tested in `face_hlab.rs` when present.

use meshforge::face::{
    detect_mouth, refine_mouth, retarget_morphs, MorphTransfer, MouthHint, MouthOptions,
    RefineOptions, SparseDeltas,
};

fn load(path: &str) -> (Vec<[f32; 3]>, Vec<[u32; 3]>) {
    let p = format!("{}/../../testdata/cc0/makehuman/{path}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&p).unwrap();
    let mut v = Vec::new();
    let mut f = Vec::new();
    for l in text.lines() {
        let mut it = l.split_whitespace();
        match it.next() {
            Some("v") => {
                let x: Vec<f32> = it.take(3).map(|s| s.parse().unwrap()).collect();
                v.push([x[0], x[1], x[2]]);
            }
            Some("f") => {
                let ix: Vec<u32> = it
                    .map(|t| t.split('/').next().unwrap().parse::<u32>().unwrap() - 1)
                    .collect();
                for k in 1..ix.len() - 1 {
                    f.push([ix[0], ix[k], ix[k + 1]]);
                }
            }
            _ => {}
        }
    }
    (v, f)
}

fn hint() -> MouthHint {
    // tongue03 of testdata/cc0/makehuman/skeleton.txt, 2 cm forward.
    MouthHint {
        center: [0.0, 0.65505, 0.15521],
        radius: 0.03,
        up: [0.0, 1.0, 0.0],
        forward: [0.0, 0.0, 1.0],
    }
}

fn min_angle(p: &[[f32; 3]], t: &[u32; 3]) -> f32 {
    let q = t.map(|i| p[i as usize]);
    let mut m = 180f32;
    for k in 0..3 {
        let (o, a, b) = (q[k], q[(k + 1) % 3], q[(k + 2) % 3]);
        let u = [a[0] - o[0], a[1] - o[1], a[2] - o[2]];
        let v = [b[0] - o[0], b[1] - o[1], b[2] - o[2]];
        let d = (u[0] * v[0] + u[1] * v[1] + u[2] * v[2])
            / ((u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt()
                * (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt());
        m = m.min(d.clamp(-1.0, 1.0).acos().to_degrees());
    }
    m
}

#[test]
fn mouth_refinement_on_cc0_head() {
    let (p, f) = load("body_full.obj");
    let opts = MouthOptions::default();
    let m = detect_mouth(&p, &f, &hint(), &opts).unwrap();
    // Lip corners left/right of the midline, mouth 4-5 cm wide.
    assert!(m.corner_pos[0][0] > 0.015 && m.corner_pos[1][0] < -0.015);
    assert!((0.035..0.055).contains(&m.width), "width {}", m.width);

    let (r, _lv, _s) = refine_mouth(&p, &f, &m, &opts, 600, &RefineOptions::default()).unwrap();
    assert!(r.added_triangles() > 0 && r.added_triangles() <= 600);
    // Vertex order kept: old positions untouched, new ones appended.
    assert_eq!(&r.positions[..p.len()], &p[..]);
    // Closed, edge-manifold result (the body is closed).
    let mut e = std::collections::HashMap::new();
    for t in &r.triangles {
        for j in 0..3 {
            *e.entry((t[j], t[(j + 1) % 3])).or_insert(0) += 1;
        }
    }
    for (&(a, b), &c) in &e {
        assert_eq!(c, 1);
        assert_eq!(e.get(&(b, a)), Some(&1));
    }
    // Min angle no worse than the input's.
    let before = f.iter().map(|t| min_angle(&p, t)).fold(180f32, f32::min);
    let after = r.triangles.iter().map(|t| min_angle(&r.positions, t)).fold(180f32, f32::min);
    assert!(after >= before - 1e-3, "min angle {after} < {before}");

    // A rigid jaw-like rotation of the lower face: Frames retarget follows it
    // exactly on the new vertices.
    let pivot = [0.0f32, 0.688, 0.064];
    let (s, c) = 0.3f32.sin_cos();
    let rot = |q: [f32; 3]| {
        let y = q[1] - pivot[1];
        let z = q[2] - pivot[2];
        [q[0], pivot[1] + c * y - s * z, pivot[2] + s * y + c * z]
    };
    let d: Vec<[f32; 3]> = p
        .iter()
        .map(|&q| {
            let x = rot(q);
            [x[0] - q[0], x[1] - q[1], x[2] - q[2]]
        })
        .collect();
    let out = retarget_morphs(&p, &f, &r, &[SparseDeltas::from_dense(&d)], MorphTransfer::Frames);
    let dd = out[0].to_dense(r.positions.len());
    for i in p.len()..r.positions.len() {
        let want = rot(r.positions[i]);
        for k in 0..3 {
            assert!((r.positions[i][k] + dd[i][k] - want[k]).abs() < 1e-4);
        }
    }
}

#[test]
fn deterministic_bytes() {
    let (p, f) = load("body_game.obj");
    let (full_p, full_f) = load("body_full.obj");
    let opts = MouthOptions::default();
    let m = detect_mouth(&full_p, &full_f, &hint(), &opts).unwrap().snap_to(&p);
    let a = refine_mouth(&p, &f, &m, &opts, 150, &RefineOptions::default()).unwrap();
    let b = refine_mouth(&p, &f, &m, &opts, 150, &RefineOptions::default()).unwrap();
    assert_eq!(a.0, b.0);
    assert!(a.0.added_triangles() <= 150);
}
