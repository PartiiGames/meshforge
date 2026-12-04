//! `--det-hash`: the CC0 cases of `crates/meshforge/tests/determinism.rs`
//! (same inputs, options and FNV-1a 64 hash), so native and wasm32 hashes
//! can be compared. The dev-dependencies of meshforge's tests do not build
//! for wasm32-wasip1, so the cases are repeated here. The synthetic cases
//! are left out: their inputs come from `f32::sin`/`cos`, which differ
//! between targets, so their meshes would not be the same.

use meshforge::weights::{
    auto_weights_with, transfer_weights_with, AutoWeightsOptions, Influences4, ShoulderStyle,
    SkinnedMeshRef, TransferOptions, TriMeshRef, WeightsOutput,
};
use meshforge::{Point3, Skeleton};
use std::path::PathBuf;

#[path = "../../crates/meshforge/tests/support/garments.rs"]
mod garments;

fn fnv(h: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *h ^= b as u64;
        *h = h.wrapping_mul(0x100_0000_01b3);
    }
}

fn hash_rows(h: &mut u64, rows: &[Influences4]) {
    for (j, w) in rows {
        for k in 0..4 {
            fnv(h, &j[k].to_le_bytes());
            fnv(h, &w[k].to_bits().to_le_bytes());
        }
    }
}

fn hash_out(o: &WeightsOutput) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    hash_rows(&mut h, &o.weights);
    if let Some(w8) = &o.weights8 {
        for (j, w) in w8 {
            for k in 0..8 {
                fnv(&mut h, &j[k].to_le_bytes());
                fnv(&mut h, &w[k].to_bits().to_le_bytes());
            }
        }
    }
    h
}

fn dir() -> Option<PathBuf> {
    [
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../testdata/cc0/makehuman"),
        PathBuf::from("/cc0/makehuman"),
    ]
    .into_iter()
    .find(|d| d.join("body_phone.obj").exists())
}

fn load_obj(text: &str) -> (Vec<Point3>, Vec<u32>) {
    let mut p = Vec::new();
    let mut t = Vec::new();
    for l in text.lines() {
        let mut it = l.split_whitespace();
        match it.next() {
            Some("v") => {
                let v: Vec<f32> = it.take(3).map(|x| x.parse().unwrap()).collect();
                p.push([v[0], v[1], v[2]]);
            }
            Some("f") => {
                let f: Vec<u32> = it
                    .map(|x| x.split('/').next().unwrap().parse::<u32>().unwrap() - 1)
                    .collect();
                for k in 1..f.len() - 1 {
                    t.extend_from_slice(&[f[0], f[k], f[k + 1]]);
                }
            }
            _ => {}
        }
    }
    (p, t)
}

fn load_skeleton(text: &str) -> Skeleton {
    let mut s = Skeleton::new();
    for l in text.lines() {
        if l.starts_with('#') || l.trim().is_empty() {
            continue;
        }
        let f: Vec<&str> = l.split_whitespace().collect();
        let parent: i32 = f[1].parse().unwrap();
        let mut m = [0f32; 16];
        m[0] = 1.0;
        m[5] = 1.0;
        m[10] = 1.0;
        m[15] = 1.0;
        for c in 0..3 {
            m[12 + c] = f[2 + c].parse().unwrap();
        }
        s.add_bone(f[0], (parent >= 0).then_some(parent as u16), m)
            .unwrap();
    }
    s
}

pub fn run() {
    let Some(d) = dir() else {
        println!("SKIP: testdata/cc0 not found");
        return;
    };
    let rd = |f: &str| std::fs::read_to_string(d.join(f)).unwrap();
    let skel = load_skeleton(&rd("skeleton.txt"));
    let mut game: Option<(Vec<Point3>, Vec<u32>, Vec<Influences4>)> = None;
    for tier in ["phone", "game", "full"] {
        let (p, i) = load_obj(&rd(&format!("body_{tier}.obj")));
        let mesh = TriMeshRef::new(&p, &i);
        let out = auto_weights_with(&mesh, &skel, &AutoWeightsOptions::default()).unwrap();
        println!("    (\"cc0/{tier}\", 0x{:016x}),", hash_out(&out));
        let c = auto_weights_with(&mesh, &skel, &AutoWeightsOptions::for_correctives_runtime()).unwrap();
        println!("    (\"cc0/{tier}/correctives\", 0x{:016x}),", hash_out(&c));
        if tier == "game" {
            let o = AutoWeightsOptions {
                shoulder_style: ShoulderStyle::Hlab,
                ..Default::default()
            };
            let h = hash_out(&auto_weights_with(&mesh, &skel, &o).unwrap());
            println!("    (\"cc0/game/hlab-shoulder\", 0x{h:016x}),");
            game = Some((p.clone(), i.clone(), out.weights));
        }
    }
    let (bp, bi, bw) = game.unwrap();
    for g in ["shorts", "top"] {
        let (gp, gi) = load_obj(&rd(&format!("{g}.obj")));
        let src = SkinnedMeshRef {
            mesh: TriMeshRef::new(&bp, &bi),
            weights: &bw,
        };
        let out = transfer_weights_with(&src, &TriMeshRef::new(&gp, &gi), &TransferOptions::default())
            .unwrap();
        println!("    (\"cc0/transfer/{g}\", 0x{:016x}),", hash_out(&out));
        // the W2 garment rules (design §21.4)
        let out = transfer_weights_with(&src, &TriMeshRef::new(&gp, &gi), &TransferOptions::for_garments_v2(&skel)).unwrap();
        println!("    (\"cc0/transfer/{g}/v2\", 0x{:016x}),", hash_out(&out));
    }
    // generated garments fitted to the game body (tests/support/garments.rs)
    for g in garments::synth_garments(&bp, &skel) {
        let gi: Vec<u32> = g.tris.iter().flatten().copied().collect();
        let src = SkinnedMeshRef {
            mesh: TriMeshRef::new(&bp, &bi),
            weights: &bw,
        };
        let out = transfer_weights_with(&src, &TriMeshRef::new(&g.positions, &gi), &TransferOptions::for_garments_v2(&skel)).unwrap();
        println!("    (\"cc0/garment/{}/v2\", 0x{:016x}),", g.name, hash_out(&out));
    }
}
