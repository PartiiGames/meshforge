//! Times `decimate` on the bench sphere (UV sphere 1024 x 512, no UVs) at
//! 50 % and 10 %, single process, `--threads N` (default 4); `--no-guard`
//! times the quadric-only mode.
use meshforge::attr::AttrDomain;
use meshforge::ops::{decimate, DecimateOptions, DecimateTarget};
use meshforge::Mesh;
use std::time::Instant;

fn main() {
    let mut threads = 4;
    let mut seg = 1024;
    let mut repeat = 3;
    let mut ratios = vec![0.5f32, 0.1];
    let mut opts = DecimateOptions::default();
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut v = || it.next().expect("value");
        match a.as_str() {
            "--threads" => threads = v().parse().expect("n"),
            "--segments" => seg = v().parse().expect("n"),
            "--repeat" => repeat = v().parse().expect("n"),
            "--ratio" => ratios = vec![v().parse().expect("r")],
            "--no-guard" => opts.hausdorff_guard = false,
            x => panic!("unknown flag {x}"),
        }
    }
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build_global()
        .expect("pool");
    let mut base = Mesh::uv_sphere(1.0, seg, seg / 2);
    base.remove_attr(AttrDomain::Corner, "uv0");
    for r in ratios {
        let mut times = Vec::new();
        for _ in 0..repeat {
            let mut m = base.clone();
            let t = Instant::now();
            let res = decimate(
                &mut m,
                DecimateTarget::Ratio(r),
                &DecimateOptions::default(),
            )
            .expect("decimate");
            times.push(t.elapsed().as_secs_f64() * 1000.0);
            assert!(res.reached_target);
        }
        times.sort_by(f64::total_cmp);
        println!(
            "ratio {r}: median {:.1} ms (min {:.1})",
            times[times.len() / 2],
            times[0]
        );
    }
}
