//! Where does a decimated mesh lose its shape? For each input and target it
//! decimates with meshforge, measures every reference vertex's distance to the
//! result and reports the worst reference *shells* (connected pieces) with
//! their size and whether they survived. Numbers only; nothing is written.
//!
//! ```sh
//! cargo run --release -p meshforge-bench --bin decimate-diag -- \
//!   testdata/hlab/hero-woman/hero.glb 14392 1924 [--keep-shells] [--seams-off]
//! ```

#![allow(clippy::needless_range_loop)]

use meshforge::io::gltf::{import_with, ImportOptions};
use meshforge::ops::{decimate, DecimateOptions, DecimateTarget};
use meshforge::weights::bvh::Bvh;
use meshforge::Mesh;

fn find(p: &mut [u32], mut x: u32) -> u32 {
    while p[x as usize] != x {
        p[x as usize] = p[p[x as usize] as usize];
        x = p[x as usize];
    }
    x
}

fn tri_idx(m: &Mesh) -> Vec<[u32; 3]> {
    m.triangulate()
        .iter()
        .map(|t| t.map(|h| m.from_vertex(h).raw()))
        .collect()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let path = &args[0];
    let mut opts = DecimateOptions::default();
    let mut targets = Vec::new();
    let mut given: Option<Mesh> = None;
    let mut it = args[1..].iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--mesh" => {
                let b = std::fs::read(it.next().expect("path")).expect("read mesh");
                let (sc, _) = import_with(&b, &ImportOptions::default(), None).expect("import");
                given = Some(sc.objects[0].mesh.clone());
                targets.push(0);
            }
            "--keep-shells" => opts.keep_shells = true,
            "--seams-off" => opts.preserve_seams = false,
            "--no-guard" => opts.hausdorff_guard = false,
            x => targets.push(x.parse::<usize>().expect("triangle target")),
        }
    }
    let bytes = std::fs::read(path).expect("read");
    let (scene, _) = import_with(&bytes, &ImportOptions::default(), None).expect("import");
    let reference = scene.objects[0].mesh.clone();
    let rt = tri_idx(&reference);
    let pos = reference.positions();
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for t in &rt {
        for &v in t {
            for k in 0..3 {
                lo[k] = lo[k].min(pos[v as usize][k]);
                hi[k] = hi[k].max(pos[v as usize][k]);
            }
        }
    }
    let diag = ((hi[0] - lo[0]).powi(2) + (hi[1] - lo[1]).powi(2) + (hi[2] - lo[2]).powi(2)).sqrt();
    // Shells by shared vertex.
    let nv = reference.vertex_slots();
    let mut parent: Vec<u32> = (0..nv as u32).collect();
    for t in &rt {
        let a = find(&mut parent, t[0]);
        for &v in &t[1..] {
            let b = find(&mut parent, v);
            if a != b {
                parent[b as usize] = a;
            }
        }
    }
    let mut shell_tris = std::collections::HashMap::<u32, usize>::new();
    for t in &rt {
        *shell_tris.entry(find(&mut parent, t[0])).or_default() += 1;
    }
    let mut shell_box = std::collections::HashMap::<u32, ([f32; 3], [f32; 3])>::new();
    for t in &rt {
        for &v in t {
            let s = find(&mut parent, v);
            let e = shell_box
                .entry(s)
                .or_insert(([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]));
            for k in 0..3 {
                e.0[k] = e.0[k].min(pos[v as usize][k]);
                e.1[k] = e.1[k].max(pos[v as usize][k]);
            }
        }
    }
    let mut boundary = vec![false; nv];
    for v in reference.vertices() {
        boundary[v.index()] = reference.is_boundary_vertex(v);
    }
    {
        let mut h = std::collections::BTreeMap::<(usize, bool), usize>::new();
        let mut open = std::collections::HashSet::new();
        for v in reference.vertices() {
            if boundary[v.index()] {
                open.insert(find(&mut parent, v.raw()));
            }
        }
        for (&sh, &n) in &shell_tris {
            *h.entry((n.min(100), open.contains(&sh))).or_default() += 1;
        }
        println!("  ref shells (tris, open) -> count: {h:?}");
    }
    println!(
        "{path}: {} tris, {} shells, diag {diag:.3}",
        rt.len(),
        shell_tris.len()
    );
    for target in targets {
        let mut m = reference.clone();
        let r = match &given {
            Some(g) => {
                m = g.clone();
                meshforge::ops::DecimateResult {
                    triangles_after: m.triangulate().len(),
                    ..Default::default()
                }
            }
            None => {
                let t = std::time::Instant::now();
                let r = decimate(&mut m, DecimateTarget::Triangles(target), &opts).expect("decimate");
                println!("  decimate {target}: {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
                r
            }
        };
        let mt = tri_idx(&m);
        let bvh = Bvh::new(m.positions(), &mt);
        {
            let mut par: Vec<u32> = (0..m.vertex_slots() as u32).collect();
            for t in &mt {
                let a = find(&mut par, t[0]);
                for &v in &t[1..] {
                    let b = find(&mut par, v);
                    if a != b {
                        par[b as usize] = a;
                    }
                }
            }
            let mut st = std::collections::HashMap::<u32, usize>::new();
            for t in &mt {
                *st.entry(find(&mut par, t[0])).or_default() += 1;
            }
            let mut hist = [0usize; 4];
            let mut htri = [0usize; 4];
            for &n in st.values() {
                let b = if n <= 4 {
                    0
                } else if n <= 16 {
                    1
                } else if n <= 64 {
                    2
                } else {
                    3
                };
                hist[b] += 1;
                htri[b] += n;
            }
            println!("  output shells: {} (<=4: {} shells {} tris, <=16: {} / {}, <=64: {} / {}, bigger: {} / {})",
                st.len(), hist[0], htri[0], hist[1], htri[1], hist[2], htri[2], hist[3], htri[3]);
        }
        // Per reference vertex distance, aggregated per shell.
        let mut worst = std::collections::HashMap::<u32, (f32, u32)>::new();
        let mut all: Vec<(f32, u32)> = Vec::new();
        let mut seen = vec![false; nv];
        for t in &rt {
            for &v in t {
                if seen[v as usize] {
                    continue;
                }
                seen[v as usize] = true;
                let d = bvh
                    .closest_point(pos[v as usize], f32::INFINITY)
                    .map_or(f32::INFINITY, |h| h.dist2.sqrt())
                    / diag;
                all.push((d, v));
                let s = find(&mut parent, v);
                let e = worst.entry(s).or_insert((0.0, v));
                if d > e.0 {
                    *e = (d, v);
                }
            }
        }
        all.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut shells: Vec<(u32, f32, u32)> =
            worst.iter().map(|(&s, &(d, v))| (s, d, v)).collect();
        shells.sort_by(|a, b| b.1.total_cmp(&a.1));
        println!(
            "\n target {target}: got {} tris, max collapse err {:.4}%, worst vertex {:.3}%, p99.9 {:.3}%, p99 {:.3}%",
            r.triangles_after,
            r.max_error * 100.0,
            all[0].0 * 100.0,
            all[all.len() / 1000].0 * 100.0,
            all[all.len() / 100].0 * 100.0
        );
        // Simplified -> reference: vertices, edge midpoints and centroids.
        let rbvh = Bvh::new(pos, &rt);
        let mp = m.positions();
        let mut sr: Vec<(f32, &str, [f32; 3])> = Vec::new();
        for t in &mt {
            let c = t.map(|v| mp[v as usize]);
            let mid = |a: [f32; 3], b: [f32; 3]| {
                [
                    (a[0] + b[0]) / 2.0,
                    (a[1] + b[1]) / 2.0,
                    (a[2] + b[2]) / 2.0,
                ]
            };
            let cen = [
                (c[0][0] + c[1][0] + c[2][0]) / 3.0,
                (c[0][1] + c[1][1] + c[2][1]) / 3.0,
                (c[0][2] + c[1][2] + c[2][2]) / 3.0,
            ];
            for (q, kind) in [
                (c[0], "vert"),
                (mid(c[0], c[1]), "edge"),
                (mid(c[1], c[2]), "edge"),
                (mid(c[2], c[0]), "edge"),
                (cen, "centroid"),
            ] {
                let d = rbvh
                    .closest_point(q, f32::INFINITY)
                    .map_or(0.0, |h| h.dist2.sqrt())
                    / diag;
                sr.push((d, kind, q));
            }
        }
        sr.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (d, kind, q) in sr.iter().take(6) {
            println!(
                "  simp->ref {:.3}% at {kind} ({:.3},{:.3},{:.3})",
                d * 100.0,
                q[0],
                q[1],
                q[2]
            );
        }
        // How many output vertices fall inside each shell's box.
        for &(s, d, v) in shells.iter().take(8) {
            let (bl, bh) = shell_box[&s];
            let sd = ((bh[0] - bl[0]).powi(2) + (bh[1] - bl[1]).powi(2) + (bh[2] - bl[2]).powi(2))
                .sqrt()
                / diag;
            let inside = m
                .positions()
                .iter()
                .filter(|p| (0..3).all(|k| p[k] >= bl[k] - 1e-5 && p[k] <= bh[k] + 1e-5))
                .count();
            let p = pos[v as usize];
            println!(
                "  shell {s:>6}: {:>6} tris, size {:>6.2}%  worst {:.3}% at v{v} ({:.3},{:.3},{:.3}){}  out verts in box {inside}",
                shell_tris[&s],
                sd * 100.0,
                d * 100.0,
                p[0],
                p[1],
                p[2],
                if boundary[v as usize] { " boundary" } else { "" },
            );
        }
    }
}
