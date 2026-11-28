//! Blender automatic weights (column C), read from the JSON that
//! `bench-blender/auto_weights_dump.py` writes under the git-ignored
//! `bench-results/local/w6/blender/`. Blender vertices are matched to the
//! imported vertices by position (Blender may merge or split vertices);
//! weights are reduced to the top 4 and renormalised, the same as three.js
//! reads them.
#![allow(dead_code)]

use meshforge::weights::Influences4;
use meshforge::{Point3, Skeleton};
use std::path::PathBuf;

/// The dump for `<hero>_<tier>.json` (tier `full`, `game` or `phone`).
pub fn path(hero: &str, tier: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../bench-results/local/w6/blender")
        .join(format!("{hero}_{tier}.json"))
}

pub struct BlenderWeights {
    pub weights: Vec<Influences4>,
    /// Imported vertices with no Blender vertex within 0.1 mm.
    pub unmatched: usize,
    /// Vertices Blender left with no weight at all.
    pub empty: usize,
    pub warnings: Vec<String>,
    pub seconds: f64,
}

/// Loads and matches the dump to `pos` / `skel`; None when it is absent.
pub fn load(hero: &str, tier: &str, pos: &[Point3], skel: &Skeleton) -> Option<BlenderWeights> {
    let text = std::fs::read_to_string(path(hero, tier)).ok()?;
    let j: serde_json::Value = serde_json::from_str(&text).ok()?;
    let bp: Vec<Point3> = j["positions"]
        .as_array()?
        .iter()
        .map(|p| {
            let a = p.as_array().unwrap();
            [
                a[0].as_f64().unwrap() as f32,
                a[1].as_f64().unwrap() as f32,
                a[2].as_f64().unwrap() as f32,
            ]
        })
        .collect();
    let bw = j["weights"].as_array()?;
    // Grid hash on 1 mm cells.
    let cell = |p: Point3| {
        [
            (p[0] * 1e3).floor() as i64,
            (p[1] * 1e3).floor() as i64,
            (p[2] * 1e3).floor() as i64,
        ]
    };
    let mut grid: std::collections::HashMap<[i64; 3], Vec<usize>> = Default::default();
    for (i, &p) in bp.iter().enumerate() {
        grid.entry(cell(p)).or_default().push(i);
    }
    let bone_of = |name: &str| skel.bones.iter().position(|b| b.name == name);
    let (mut unmatched, mut empty) = (0, 0);
    let mut weights = Vec::with_capacity(pos.len());
    for &p in pos {
        let c = cell(p);
        let mut best = (f32::INFINITY, usize::MAX);
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(v) = grid.get(&[c[0] + dx, c[1] + dy, c[2] + dz]) {
                        for &i in v {
                            let d = (0..3).map(|k| (bp[i][k] - p[k]).powi(2)).sum::<f32>();
                            if d < best.0 {
                                best = (d, i);
                            }
                        }
                    }
                }
            }
        }
        let mut row: Vec<(u16, f32)> = Vec::new();
        if best.1 != usize::MAX && best.0 < 1e-8 {
            for e in bw[best.1].as_array().unwrap() {
                let (n, w) = (e[0].as_str().unwrap(), e[1].as_f64().unwrap() as f32);
                if let Some(b) = bone_of(n) {
                    row.push((b as u16, w));
                }
            }
        } else {
            unmatched += 1;
        }
        row.sort_by(|a, b| b.1.total_cmp(&a.1));
        row.truncate(4);
        let s: f32 = row.iter().map(|x| x.1).sum();
        let mut out: Influences4 = ([0; 4], [0.0; 4]);
        if s > 0.0 {
            for (k, (b, w)) in row.iter().enumerate() {
                out.0[k] = *b;
                out.1[k] = w / s;
            }
        } else {
            // No weight: Blender leaves the vertex at the armature origin's
            // rest; the root joint is the closest equivalent.
            empty += 1;
            out.1[0] = 1.0;
        }
        weights.push(out);
    }
    Some(BlenderWeights {
        weights,
        unmatched,
        empty,
        warnings: j["warnings"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default(),
        seconds: j["parent_set_seconds"].as_f64().unwrap_or(0.0),
    })
}
