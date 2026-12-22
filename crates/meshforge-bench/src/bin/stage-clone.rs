//! Cost of a position-only modifier stage on a ~100k-vertex mesh (cow-topo
//! track): `Mesh::clone` alone, and a fresh one-stage `transform` stack's
//! `evaluate`, each timed (median of `--repeat`) and its peak extra memory
//! measured once in the same process (Linux VmHWM reset, after malloc_trim).
//! Uses the public API only, so the same file builds on any recent sha
//! (minus the `cow-only` line).
//!
//! `stage-clone [--n 320] [--repeat 30] [--uv]`: an n x n quad grid
//! ((n+1)^2 vertices); `--uv` adds a corner `uv0` layer.

use meshforge::attr::{AttrDomain, AttrKind, UV0};
use meshforge::modifiers::{ModifierKind, ModifierStack};
use meshforge::Mesh;
use std::time::Instant;

fn status_kib(key: &str) -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    s.lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))
        .and_then(|v| v.split_whitespace().next()?.parse().ok())
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn trim() {
    unsafe extern "C" {
        fn malloc_trim(pad: usize) -> i32;
    }
    // SAFETY: glibc's malloc_trim takes no pointers and is thread-safe.
    unsafe {
        malloc_trim(0);
    }
}
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn trim() {}

/// Peak extra KiB of `f` over the RSS before it (None without /proc).
fn peak_extra<T>(f: impl FnOnce() -> T) -> (Option<u64>, T) {
    trim();
    let reset = std::fs::write("/proc/self/clear_refs", "5").is_ok();
    let before = status_kib("VmRSS");
    let r = f();
    let peak = status_kib("VmHWM");
    let extra = match (reset, before, peak) {
        (true, Some(b), Some(p)) => Some(p.saturating_sub(b)),
        _ => None,
    };
    (extra, r)
}

fn median_ms(repeat: usize, mut f: impl FnMut()) -> (f64, f64) {
    let mut t: Vec<f64> = (0..repeat)
        .map(|_| {
            let s = Instant::now();
            f();
            s.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    t.sort_by(|a, b| a.total_cmp(b));
    (t[t.len() / 2], t[0])
}

fn main() {
    let mut n = 320usize;
    let mut repeat = 30usize;
    let mut uv = false;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--n" => n = it.next().and_then(|x| x.parse().ok()).expect("--n N"),
            "--repeat" => repeat = it.next().and_then(|x| x.parse().ok()).expect("--repeat R"),
            "--uv" => uv = true,
            _ => panic!("unknown argument {a}"),
        }
    }
    let w = n + 1;
    let mut pos = Vec::with_capacity(w * w);
    for j in 0..w {
        for i in 0..w {
            let (x, y) = (i as f32 / n as f32, j as f32 / n as f32);
            pos.push([x, y, 0.1 * (x * 7.0).sin() * (y * 5.0).cos()]);
        }
    }
    let mut faces = Vec::with_capacity(n * n);
    for j in 0..n {
        for i in 0..n {
            let v = (j * w + i) as u32;
            faces.push(vec![v, v + 1, v + 1 + w as u32, v + w as u32]);
        }
    }
    let mut base = Mesh::from_polygons(&pos, &faces).expect("grid");
    if uv {
        base.add_attr(AttrDomain::Corner, UV0, AttrKind::Vec2);
    }
    drop((pos, faces));
    // As a command session keeps its meshes (the line is dropped when this
    // file is built at a sha before copy-on-write meshes).
    base.share(); // cow-only
    let stage = ModifierKind::Transform {
        translate: [0.1, 0.0, 0.0],
        rotate_deg: [0.0, 0.0, 30.0],
        scale: [1.0, 1.0, 1.0],
    };
    let eval = |b: &Mesh| {
        let mut st = ModifierStack::new();
        st.push(stage.clone());
        st.evaluate(b).mesh
    };

    let (clone_kib, c) = peak_extra(|| base.clone());
    drop(c);
    let (eval_kib, e) = peak_extra(|| eval(&base));
    assert_eq!(e.num_vertices(), base.num_vertices());
    drop(e);
    let (clone_ms, clone_min) = median_ms(repeat, || drop(std::hint::black_box(base.clone())));
    let (eval_ms, eval_min) = median_ms(repeat, || drop(std::hint::black_box(eval(&base))));
    println!(
        "STAGE_CLONE verts {} faces {} uv {} | clone median_ms {:.3} min_ms {:.3} peak_extra_kib {} | transform_stage median_ms {:.3} min_ms {:.3} peak_extra_kib {}",
        base.num_vertices(),
        base.num_faces(),
        uv,
        clone_ms,
        clone_min,
        clone_kib.map_or("-".into(), |k| k.to_string()),
        eval_ms,
        eval_min,
        eval_kib.map_or("-".into(), |k| k.to_string()),
    );
}
