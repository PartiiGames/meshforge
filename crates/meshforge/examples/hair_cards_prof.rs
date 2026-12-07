//! Profiling driver for hair_cards (not part of the API): builds the
//! hair_cards_50k input and runs cards_from_strands REPS times.
use meshforge::hair_cards::{cards_from_strands, synth, CardOptions, StrandsRef};
fn main() {
    let threads: usize = std::env::args().nth(1).and_then(|v| v.parse().ok()).unwrap_or(4);
    rayon::ThreadPoolBuilder::new().num_threads(threads).build_global().unwrap();
    let (c, n) = synth::clumped_ball(50_000, 16, 800);
    let s = StrandsRef { offsets: &c.offsets, positions: &c.positions, radius: &c.width, root_normals: &n };
    let o = CardOptions::default();
    let reps: usize = std::env::var("REPS").ok().and_then(|v| v.parse().ok()).unwrap_or(50);
    let mut ms = vec![];
    let mut stages: Vec<(&str, Vec<f32>)> = vec![];
    for _ in 0..reps {
        let t = std::time::Instant::now();
        let h = cards_from_strands(s, &o).unwrap();
        ms.push(t.elapsed().as_secs_f64() * 1e3);
        if stages.is_empty() { stages = h.report.timings_ms.iter().map(|(k, _)| (*k, vec![])).collect(); }
        for (a, b) in stages.iter_mut().zip(&h.report.timings_ms) { a.1.push(b.1); }
        std::hint::black_box(h);
    }
    let h = cards_from_strands(s, &o).unwrap();
    let mut x: u64 = 0xcbf29ce484222325;
    let mut eat = |v: u32| { x ^= v as u64; x = x.wrapping_mul(0x100000001b3); };
    for l in &h.lods {
        for p in &l.positions { for c in p { eat(c.to_bits()); } }
        for p in &l.normals { for c in p { eat(c.to_bits()); } }
        for p in &l.tangents { for c in p { eat(c.to_bits()); } }
        for p in &l.uvs { for c in p { eat(c.to_bits()); } }
        for t in &l.triangles { for c in t { eat(*c); } }
        for c in &l.strand_card { eat(*c); }
    }
    println!("HASH {x:016x}");
    ms.sort_by(|a, b| a.total_cmp(b));
    let med = |v: &mut Vec<f32>| { v.sort_by(|a, b| a.total_cmp(b)); v[v.len() / 2] };
    let st: Vec<String> = stages.iter_mut().map(|(k, v)| format!("{k} {:.2}", med(v))).collect();
    println!("PROF threads={threads} median {:.2} min {:.2} stages {st:?}", ms[ms.len() / 2], ms[0]);
}
