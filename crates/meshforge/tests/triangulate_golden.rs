//! Golden hashes of `Mesh::to_triangles` taken at f15e5b2 (before the
//! "no duplicate diagonal" triangulation change): faces without a diagonal
//! the mesh already has must triangulate exactly as before. Print the
//! current values with `MESHFORGE_PRINT_HASHES=1 cargo test --test
//! triangulate_golden -- --nocapture`.

use meshforge::{Mesh, Point3};

fn fnv(tris: &[[u32; 3]]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for t in tris {
        for i in t {
            for b in i.to_le_bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(0x100_0000_01b3);
            }
        }
    }
    h
}

fn cases() -> Vec<(&'static str, Mesh)> {
    let mut v: Vec<(&'static str, Mesh)> = Vec::new();
    // L-shaped hexagon (concave).
    let l: Vec<Point3> = vec![
        [0.0, 0.0, 0.0],
        [2.0, 0.0, 0.0],
        [2.0, 1.0, 0.0],
        [1.0, 1.0, 0.0],
        [1.0, 2.0, 0.0],
        [0.0, 2.0, 0.0],
    ];
    v.push((
        "l_hexagon",
        Mesh::from_polygons(&l, &[vec![0u32, 1, 2, 3, 4, 5]]).unwrap(),
    ));
    // 7-point star (14-gon, alternating radii), slightly non-planar.
    let star: Vec<Point3> = (0..14)
        .map(|k| {
            let a = std::f32::consts::TAU * k as f32 / 14.0;
            let r = if k % 2 == 0 { 1.0 } else { 0.4 };
            [r * a.cos(), r * a.sin(), 0.01 * (k % 3) as f32]
        })
        .collect();
    v.push((
        "star_14",
        Mesh::from_polygons(&star, &[(0..14u32).collect::<Vec<_>>()]).unwrap(),
    ));
    // Concave quad (arrowhead) and a convex quad strip.
    let dart: Vec<Point3> = vec![
        [0.0, 0.0, 0.0],
        [1.0, 0.3, 0.0],
        [2.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
    ];
    v.push((
        "dart_quad",
        Mesh::from_polygons(&dart, &[vec![0u32, 1, 2, 3]]).unwrap(),
    ));
    // Inset: hexagonal cap of a cylinder, inset (hexagon + ring quads).
    let mut cyl = Mesh::cylinder(0.5, 1.0, 6, true);
    let cap: Vec<_> = cyl
        .faces()
        .filter(|&f| cyl.face_degree(f) == 6)
        .take(1)
        .collect();
    meshforge::ops::inset_faces(&mut cyl, &cap, 0.1, 0.05, false).unwrap();
    v.push(("inset_hex_cap", cyl));
    let mut cube = Mesh::cube(1.0);
    let all: Vec<_> = cube.faces().collect();
    meshforge::ops::inset_faces(&mut cube, &all, 0.1, -0.05, true).unwrap();
    v.push(("inset_cube_individual", cube));
    // Bridged hole: an outer square and an inner square joined by a bridge
    // edge walked both ways, so the face visits two vertices twice.
    let bh: Vec<Point3> = vec![
        [0.0, 0.0, 0.0],
        [4.0, 0.0, 0.0],
        [4.0, 4.0, 0.0],
        [0.0, 4.0, 0.0],
        [1.0, 1.0, 0.0],
        [1.0, 3.0, 0.0],
        [3.0, 3.0, 0.0],
        [3.0, 1.0, 0.0],
    ];
    let m = Mesh::from_polygons(&bh, &[vec![0u32, 1, 2, 3, 0, 4, 5, 6, 7, 4]]).unwrap();
    assert!(
        m.faces().any(|f| m.face_degree(f) == 10),
        "one face walks the bridge twice"
    );
    v.push(("bridged_hole", m));
    // Primitives (quads, triangle fans, n-gon caps).
    v.push(("uv_sphere", Mesh::uv_sphere(1.0, 24, 12)));
    v.push(("torus", Mesh::torus(1.0, 0.3, 24, 12)));
    v.push(("cylinder_cap_32", Mesh::cylinder(0.5, 1.0, 32, true)));
    v.push(("capsule", Mesh::capsule(0.4, 1.0, 16, 6)));
    #[cfg(feature = "boolean")]
    {
        use meshforge::ops::{boolean, BooleanOp, BooleanOptions};
        let a = Mesh::cube(1.0);
        let mut b = Mesh::cylinder(0.2, 2.0, 24, true);
        for p in b.positions_mut() {
            p[0] += 0.1;
        }
        let d = boolean(&a, &b, BooleanOp::Difference, &BooleanOptions::default()).unwrap();
        v.push(("boolean_drilled_cube", d));
        let mut c = Mesh::uv_sphere(0.7, 24, 12);
        for p in c.positions_mut() {
            p[1] += 0.5;
        }
        let u = boolean(
            &Mesh::cube(1.0),
            &c,
            BooleanOp::Union,
            &BooleanOptions::default(),
        )
        .unwrap();
        v.push(("boolean_union", u));
    }
    v
}

#[test]
fn to_triangles_matches_f15e5b2() {
    let print = std::env::var("MESHFORGE_PRINT_HASHES").is_ok();
    let want: &[(&str, u64)] = &[
        ("l_hexagon", 0x005c582f35be3023),
        ("star_14", 0x3813aa33d496b5d1),
        ("dart_quad", 0x3832ca12462bb7b7),
        ("inset_hex_cap", 0x87f12c496c15b83d),
        ("inset_cube_individual", 0x45e93d97a8b57c65),
        ("bridged_hole", 0x02205bc21405a70f),
        ("uv_sphere", 0xef04a77a625b3b5a),
        ("torus", 0xdcc483e1c66a667a),
        ("cylinder_cap_32", 0x4e4d595267322875),
        ("capsule", 0xba6e9f2996103fe5),
        #[cfg(feature = "boolean")]
        ("boolean_drilled_cube", 0x0042a25f892c49c4),
        #[cfg(feature = "boolean")]
        ("boolean_union", 0xc77fdc6a6ade8da6),
    ];
    let mut got = Vec::new();
    for (name, m) in cases() {
        m.validate().unwrap();
        let h = fnv(&m.to_triangles());
        if print {
            println!("        (\"{name}\", 0x{h:016x}),");
        }
        got.push((name, h));
    }
    for (name, h) in &got {
        let w = want
            .iter()
            .find(|(n, _)| n == name)
            .unwrap_or_else(|| panic!("{name}: no golden value"));
        assert_eq!(*h, w.1, "{name}: triangulation changed (got 0x{h:016x})");
    }
    assert_eq!(got.len(), want.len());
}
