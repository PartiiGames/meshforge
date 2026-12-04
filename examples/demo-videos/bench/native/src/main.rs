//! Times the demo machine build (machine-steps.json) with the native
//! meshforge command API, in process: a fresh Session per run, one
//! apply_json call per step, exactly as the browser demo does.
//!
//!   demo-machine-bench machine-steps.json RUNS
//!
//! Prints one JSON object: every run's total, the per-step medians and the
//! final triangle count.
// SPDX-License-Identifier: MIT OR Apache-2.0
use meshforge::command::Session;
use serde_json::{json, Value};
use std::time::Instant;

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = v.len();
    if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let steps: Value = serde_json::from_str(&std::fs::read_to_string(&args[1]).expect("read steps")).expect("parse steps");
    let runs: usize = args.get(2).map(|s| s.parse().unwrap()).unwrap_or(15);
    let steps: Vec<(String, String)> = steps
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["caption"].as_str().unwrap().to_string(), s["cmds"].to_string()))
        .collect();
    let mut totals = Vec::new();
    let mut per_step: Vec<Vec<f64>> = vec![Vec::new(); steps.len()];
    let mut tris = 0u64;
    for run in 0..=runs {
        let mut s = Session::new();
        let t0 = Instant::now();
        for (i, (cap, cmds)) in steps.iter().enumerate() {
            let t = Instant::now();
            let reply = s.apply_json(cmds);
            let ms = t.elapsed().as_secs_f64() * 1e3;
            if run == 0 {
                let r: Value = serde_json::from_str(&reply).unwrap();
                if r["ok"] != json!(true) {
                    eprintln!("step {i} ({cap}) failed: {reply}");
                    std::process::exit(1);
                }
            } else {
                per_step[i].push(ms);
            }
        }
        let total = t0.elapsed().as_secs_f64() * 1e3;
        if run == 0 {
            // Warm-up run, untimed; count the triangles of what it built.
            let q: Value = serde_json::from_str(&s.apply_json(r#"{"op":"query"}"#)).unwrap();
            let q = if q["result"].is_null() { q } else { q["result"].clone() };
            for o in q["query"]["objects"].as_array().map(|a| a.to_vec()).unwrap_or_default() {
                let name = o["name"].as_str().unwrap_or_default().to_string();
                let c: Value = serde_json::from_str(&s.apply_json(&json!({"op":"query","object":name,"include":["counts"]}).to_string())).unwrap();
                let c = if c["result"].is_null() { c } else { c["result"].clone() };
                tris += c["query"]["counts"]["triangles"].as_u64().unwrap_or(0);
            }
        } else {
            totals.push(total);
        }
    }
    let mut sorted = totals.clone();
    let med = median(&mut sorted);
    let step_meds: Vec<Value> = steps
        .iter()
        .zip(per_step.iter_mut())
        .map(|((cap, _), v)| json!({"step": cap, "median_ms": (median(v) * 1000.0).round() / 1000.0}))
        .collect();
    println!("{}", json!({"runs": runs, "totals_ms": totals, "median_ms": med, "steps": step_meds, "tris": tris}));
}
