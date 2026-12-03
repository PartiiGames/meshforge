//! Cost of the `"health":true` reply block at about 1k, 10k and 100k
//! triangles (closed UV spheres): the health check alone, and a
//! whole-object `transform` reply with and without it (median of
//! `--repeat` runs, one thread). Prints one JSON line per size.
use meshforge::command::Session;
use std::time::Instant;

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn main() {
    let mut repeat = 21;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--repeat" => repeat = it.next().expect("n").parse().expect("n"),
            x => panic!("unknown flag {x}"),
        }
    }
    rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build_global()
        .expect("pool");
    for (seg, rings) in [(32u32, 16u32), (100, 50), (316, 160)] {
        let mut s = Session::new();
        let r = s.apply_json(&format!(
            r#"{{"op":"create_primitive","kind":"uv_sphere","name":"s","segments":{seg},"rings":{rings}}}"#
        ));
        assert!(r.contains(r#""ok":true"#), "{r}");
        let tris = s.object("s").unwrap().mesh.triangulate().len();
        let mut health = Vec::new();
        let mut plain = Vec::new();
        let mut with = Vec::new();
        let (mut plain_bytes, mut with_bytes) = (0, 0);
        for _ in 0..repeat {
            let t = Instant::now();
            let h = s.health("s").unwrap();
            health.push(t.elapsed().as_secs_f64() * 1e3);
            assert!(h.closed && !h.self_intersecting, "{h:?}");
            let t = Instant::now();
            let r = s.apply_json(
                r#"{"op":"transform","object":"s","target":"object","translate":[0.001,0,0]}"#,
            );
            plain.push(t.elapsed().as_secs_f64() * 1e3);
            plain_bytes = r.len();
            let t = Instant::now();
            let r = s.apply_json(
                r#"{"op":"transform","object":"s","target":"object","translate":[-0.001,0,0],"health":true}"#,
            );
            with.push(t.elapsed().as_secs_f64() * 1e3);
            with_bytes = r.len();
            assert!(r.contains(r#""closed":true"#), "{r}");
        }
        println!(
            "{{\"tris\":{tris},\"health_ms\":{:.3},\"transform_ms\":{:.3},\"transform_health_ms\":{:.3},\"reply_bytes\":{plain_bytes},\"reply_health_bytes\":{with_bytes},\"repeat\":{repeat}}}",
            median(health),
            median(plain),
            median(with)
        );
    }
}
