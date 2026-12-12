//! Times the cloth look pipeline (`ops::cloth::apply_look`: subdivide,
//! solidify, corner normals) on a result mesh (`.mfbq`), counts
//! self-intersections before and after, and writes the look mesh.
//!
//!   cloth-look --in raw.mfbq [--out look.mfbq] [--normals-out look.cn]
//!              [--thickness 0.003] [--offset 0] [--subdivide 1]
//!              [--normals smooth|auto[:ANGLE]]
//!              [--threads 4] [--repeat 5] [--self-x] [--count-only]
//!
//! `--normals smooth` (default) is `LookNormals::SmoothShells`; `auto` is
//! `LookNormals::Auto(30)` (or the angle given), the same angle test as
//! Blender's Smooth by Angle and what the command path's export does.
//! `--normals-out` writes the corner normals as raw little-endian f32
//! triples in face-corner order (the `.mfbq` corner order). Prints one JSON
//! line. `--count-only` skips the pipeline and only counts the input's
//! self-intersections (for meshes made elsewhere).
use meshforge::attr::{AttrDomain, NORMAL};
use meshforge::ops::cloth::{apply_look, ClothLook, LookNormals};
use meshforge::ops::self_intersections;
use meshforge_bench::meshfile::MeshFile;
use std::path::PathBuf;
use std::time::Instant;

fn main() {
    let mut input = None;
    let mut out = None;
    let mut nout = None;
    let mut threads = 4;
    let mut repeat = 5;
    let mut selfx = false;
    let mut count_only = false;
    let mut look = ClothLook::default();
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut v = || it.next().expect("value");
        match a.as_str() {
            "--in" => input = Some(PathBuf::from(v())),
            "--out" => out = Some(PathBuf::from(v())),
            "--normals-out" => nout = Some(PathBuf::from(v())),
            "--thickness" => look.thickness = v().parse().expect("t"),
            "--offset" => look.offset = v().parse().expect("o"),
            "--subdivide" => look.subdivide = v().parse().expect("n"),
            "--normals" => {
                look.normals = match v().as_str() {
                    "smooth" => LookNormals::SmoothShells,
                    "auto" => LookNormals::Auto(30.0),
                    x => match x.strip_prefix("auto:") {
                        Some(a) => LookNormals::Auto(a.parse().expect("angle")),
                        None => panic!("--normals smooth|auto[:ANGLE], got {x}"),
                    },
                }
            }
            "--threads" => threads = v().parse().expect("n"),
            "--repeat" => repeat = v().parse().expect("n"),
            "--self-x" => selfx = true,
            "--count-only" => count_only = true,
            x => panic!("unknown flag {x}"),
        }
    }
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build_global()
        .expect("pool");
    let input = input.expect("--in");
    let f = MeshFile::read(&input).expect("read");
    let raw = f.to_mesh(&f.pos).expect("mesh");
    let sx = |m: &meshforge::Mesh| {
        let s = self_intersections(m, usize::MAX);
        assert!(s.complete, "self-intersection count incomplete");
        (s.count, s.within_shell)
    };
    if count_only {
        let (c, w) = sx(&raw);
        println!(
            "{{\"in\":{:?},\"faces\":{},\"self_x\":{c},\"self_x_within_shell\":{w}}}",
            input.display().to_string(),
            raw.num_faces()
        );
        return;
    }
    let mut times = Vec::new();
    let mut res = None;
    for _ in 0..repeat.max(1) {
        let t = Instant::now();
        let m = apply_look(&raw, &look).expect("look");
        times.push(t.elapsed().as_secs_f64() * 1000.0);
        res = Some(m);
    }
    let m = res.unwrap();
    m.validate().expect("valid look mesh");
    let mut sorted = times.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = sorted[sorted.len() / 2];
    // Stage split of one more run (subdivide, solidify, normals), for profiling.
    let stages = {
        use meshforge::modifiers::{solidify, SolidifyOptions};
        use meshforge::ops::subdivide_catmull_clark;
        let t = Instant::now();
        let mut s = raw.clone();
        let t_clone = t.elapsed().as_secs_f64() * 1000.0;
        let t = Instant::now();
        if look.subdivide > 0 {
            subdivide_catmull_clark(&mut s, look.subdivide);
        }
        let t_sub = t.elapsed().as_secs_f64() * 1000.0;
        let t = Instant::now();
        if look.thickness > 0.0 {
            let o = SolidifyOptions {
                thickness: look.thickness,
                offset: look.offset,
                even_thickness: false,
                fill_rim: true,
            };
            solidify(&mut s, &o).expect("solidify");
        }
        let t_sol = t.elapsed().as_secs_f64() * 1000.0;
        // Normals: the rest of the median run.
        let rest = median - t_clone - t_sub - t_sol;
        format!("{{\"clone\":{t_clone:.3},\"subdivide\":{t_sub:.3},\"solidify\":{t_sol:.3},\"normals_and_rest\":{rest:.3}}}")
    };
    if let Some(p) = &out {
        MeshFile::from_mesh(&m, None, None).write(p).expect("write");
    }
    if let Some(p) = &nout {
        let n = m
            .attr(AttrDomain::Corner, NORMAL)
            .and_then(|a| a.as_vec3())
            .expect("normals");
        let mut b = Vec::new();
        for fc in m.faces() {
            for h in m.face_halfedges(fc) {
                for x in n[h.index()] {
                    b.extend_from_slice(&x.to_le_bytes());
                }
            }
        }
        std::fs::write(p, b).expect("write normals");
    }
    // Self-intersections (crossing face pairs, of them within one shell):
    // the raw drape, the subdivided drape without thickness (crossings
    // scale with the face count) and the whole look.
    let (sx_before, sx_sub, sx_after) = if selfx {
        let sub = apply_look(
            &raw,
            &ClothLook {
                thickness: 0.0,
                ..look
            },
        )
        .expect("look");
        let (a, s, b) = (sx(&raw), sx(&sub), sx(&m));
        (
            format!("[{},{}]", a.0, a.1),
            format!("[{},{}]", s.0, s.1),
            format!("[{},{}]", b.0, b.1),
        )
    } else {
        ("null".into(), "null".into(), "null".into())
    };
    println!(
        "{{\"in\":{:?},\"threads\":{threads},\"normals\":\"{:?}\",\"thickness\":{},\"offset\":{},\"subdivide\":{},\"faces_in\":{},\"faces_out\":{},\"verts_out\":{},\"median_ms\":{median:.3},\"times_ms\":{:?},\"stages_ms\":{stages},\"self_x_before\":{sx_before},\"self_x_subdivided\":{sx_sub},\"self_x_after\":{sx_after}}}",
        input.display().to_string(),
        look.normals,
        look.thickness,
        look.offset,
        look.subdivide,
        raw.num_faces(),
        m.num_faces(),
        m.num_vertices(),
        times.iter().map(|t| (t * 1000.0).round() / 1000.0).collect::<Vec<_>>()
    );
}
