//! Host probe: the costs that make short multi-threaded ops host-sensitive.
//! Prints one `PROBE` line per measurement (medians over repeats):
//!
//! * `fault_ns_per_page`: first touch of freshly mapped anonymous memory,
//! * `refault_ns_per_page`: the same after free + re-allocate (glibc),
//! * `memcpy_gbs`: copy bandwidth of a warm 64 MiB buffer,
//! * `fp_loop_ms`: a fixed single-thread FP loop (CPU speed),
//! * `forkjoin_us[idle]`: one 4-way rayon join on a 4-thread pool after the
//!   pool sat idle for `idle` (wake-up latency of parked workers),
//! * `fill_us[n]`: a `par_iter_mut().with_min_len(2048)` fill of n u32s, as
//!   used by the edit ops, vs the same fill on one thread.
//!
//! usage: hostprobe [threads=4]
use rayon::prelude::*;
use std::hint::black_box;
use std::time::{Duration, Instant};

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn main() {
    let threads: usize = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(4);
    let page = 4096usize;

    // Page faults: fresh mapping (mmap'd: well above glibc's threshold).
    let n = 64 << 20;
    let mut first = Vec::new();
    for _ in 0..7 {
        let t = Instant::now();
        // One byte per page into the fresh allocation's spare capacity
        // (no set_len over memory that was never written).
        let mut v: Vec<u8> = Vec::with_capacity(n);
        for b in v.spare_capacity_mut().iter_mut().step_by(page) {
            b.write(1);
        }
        black_box(v.spare_capacity_mut().as_ptr());
        first.push(t.elapsed().as_secs_f64() * 1e9 / (n / page) as f64);
        drop(v);
    }
    println!(
        "PROBE fault_ns_per_page {:.0} (first {:.0}, all {:?})",
        median(first.clone()),
        first[0],
        first.iter().map(|x| *x as u64).collect::<Vec<_>>()
    );

    // Medium allocs (1 MiB, like one op's arrays): alloc, touch, free, x many.
    let m = 1 << 20;
    let mut med = Vec::new();
    for _ in 0..50 {
        let t = Instant::now();
        let v = vec![1u8; m];
        black_box(&v);
        drop(v);
        med.push(t.elapsed().as_secs_f64() * 1e6);
    }
    println!("PROBE alloc_touch_free_1mib_us {:.1}", median(med));

    // Bandwidth.
    let src = vec![1u8; n];
    let mut dst = vec![0u8; n];
    let mut bw = Vec::new();
    for _ in 0..7 {
        let t = Instant::now();
        dst.copy_from_slice(&src);
        black_box(&dst);
        bw.push(n as f64 / t.elapsed().as_secs_f64() / 1e9);
    }
    println!("PROBE memcpy_gbs {:.1}", median(bw));

    // CPU speed.
    let mut fl = Vec::new();
    for _ in 0..7 {
        let t = Instant::now();
        let mut x = 1.0f64;
        for i in 0..20_000_000u64 {
            x = black_box(x * 1.000_000_1 + (i & 7) as f64 * 1e-9);
        }
        black_box(x);
        fl.push(t.elapsed().as_secs_f64() * 1e3);
    }
    println!("PROBE fp_loop_ms {:.2}", median(fl));

    // Fork-join wake-up latency after idle.
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .unwrap();
    pool.install(|| {
        for idle_us in [0u64, 50, 200, 1000, 10_000] {
            let mut v = Vec::new();
            for _ in 0..40 {
                if idle_us > 0 {
                    std::thread::sleep(Duration::from_micros(idle_us));
                }
                let t = Instant::now();
                rayon::broadcast(|c| black_box(c.index()));
                v.push(t.elapsed().as_secs_f64() * 1e6);
            }
            println!("PROBE forkjoin_us[idle={idle_us}us] {:.1}", median(v));
        }
        // Back-to-back fills, as an op does them: parallel vs one thread.
        for n in [4096usize, 32_768, 131_072, 524_288] {
            let mut out = vec![0u32; n];
            let (mut par, mut seq) = (Vec::new(), Vec::new());
            for _ in 0..30 {
                let t = Instant::now();
                for _ in 0..10 {
                    out.par_iter_mut()
                        .with_min_len(2048)
                        .enumerate()
                        .for_each(|(i, o)| *o = (i as u32).wrapping_mul(2_654_435_761));
                }
                black_box(&out);
                par.push(t.elapsed().as_secs_f64() * 1e6 / 10.0);
                let t = Instant::now();
                for _ in 0..10 {
                    out.iter_mut()
                        .enumerate()
                        .for_each(|(i, o)| *o = (i as u32).wrapping_mul(2_654_435_761));
                }
                black_box(&out);
                seq.push(t.elapsed().as_secs_f64() * 1e6 / 10.0);
            }
            println!(
                "PROBE fill_us[n={n}] par={:.1} seq={:.1}",
                median(par),
                median(seq)
            );
        }
    });
}
