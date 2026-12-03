//! hlab's snarl gum rule as the camera sees it, on hlab's shipped game
//! files (hlab data, never committed; skipped without `FACE2_DIR`). A
//! port, for measuring only, of hlab's `snarl_gum_camera` test (hlab
//! 7bfa34732): the mesh's own `snarl` preset (mesh extras
//! `hlab_expressions`) applied to its morph targets at rest (no joint
//! turns), seen through the council's face camera (16° field of view, a
//! 0.44 m view, aimed 35 mm under the eyes, level), in a z-buffer of the
//! skin over the upper teeth, the lower teeth and the tongue at 0.1 mm.
//! The game tier merges the mouth into the skin: the teeth are the
//! vertices whose colour alpha marks them (soft 253, crown 254), split
//! into upper and lower by their connected pieces' mean height. The share
//! of the upper gum's height the camera sees, per band over the incisors
//! and canines (±16 mm, 8 bands) and over the whole arch. hlab's band is
//! 0.25 to 0.5.
//!
//! Files: `FACE2_DIR/<who>-game-{makehuman,4eb161b}.glb`. The test checks
//! the port against hlab's own numbers on the hero man (hlab 7bfa34732:
//! 0.243 at 4eb161b, 0.288 with MakeHuman's weights) and prints every body.
//! The measure has no skinning: weights reach it only through hlab's
//! game-tier reduction, which keeps different vertices and triangles when
//! the weights differ (design §19.1).

use meshforge::io::gltf::{import_with, read_materials, read_primitive, ImportOptions};
use serde_json::Value;
use std::path::PathBuf;

const HALF: f32 = 0.016;
const BANDS: usize = 8;
const BAND_MIN: u32 = 400;
const PIXEL: f32 = 0.0001;
const SPAN: f32 = 0.44;
const FOV: f32 = 16.0;
const DROP: f32 = 0.035;
const SOFT_ALPHA: u8 = 253;
const CROWN_ALPHA: u8 = 254;

const NONE: u8 = 0;
const SKIN: u8 = 1;
const GUM: u8 = 2;
const CROWN: u8 = 3;
const OTHER: u8 = 4;

/// One drawn primitive: positions (posed), indices and per-vertex kind.
type Drawn = (Vec<[f32; 3]>, Vec<u32>, Vec<u8>);

fn glb_json(bytes: &[u8]) -> Value {
    let n = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    serde_json::from_slice(&bytes[20..20 + n]).unwrap()
}

fn find(p: &mut [usize], mut i: usize) -> usize {
    while p[i] != i {
        p[i] = p[p[i]];
        i = p[i];
    }
    i
}

/// Per band: the share of the bare gum the camera sees (`None`: under
/// `BAND_MIN` bare pixels), and the whole arch's share.
pub fn snarl_view(bytes: &[u8]) -> (Vec<Option<f32>>, f32) {
    let doc = glb_json(bytes);
    let (mi, mesh) = doc["meshes"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .find(|(_, m)| m["extras"]["hlab_expressions"].is_array())
        .expect("a mesh with hlab_expressions");
    let names: Vec<&str> = mesh["extras"]["targetNames"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_str().unwrap_or(""))
        .collect();
    let snarl = mesh["extras"]["hlab_expressions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == "snarl")
        .expect("a snarl preset");
    let weight = |name: &str| snarl["weights"][name].as_f64().unwrap_or(0.0) as f32;
    // The eyes at bind.
    let (scene, _) = import_with(bytes, &ImportOptions::default(), None).unwrap();
    let skel = &scene.skeletons[0];
    let joint = |name: &str| {
        let b = skel
            .bones
            .iter()
            .find(|b| b.name.rsplit(':').next() == Some(name))
            .unwrap_or_else(|| panic!("no {name}"));
        [b.bind[12], b.bind[13], b.bind[14]]
    };
    let (l, r) = (joint("LeftEye"), joint("RightEye"));
    let target = [
        0.5 * (l[0] + r[0]),
        0.5 * (l[1] + r[1]) - DROP,
        0.5 * (l[2] + r[2]),
    ];
    let d = (SPAN / 2.0) / (FOV.to_radians() / 2.0).tan();
    let cam_z = target[2] + d;
    let mats = read_materials(bytes).unwrap();
    let mut drawn: Vec<Drawn> = Vec::new();
    for (pi, p) in mesh["primitives"].as_array().unwrap().iter().enumerate() {
        let material = p["material"]
            .as_u64()
            .and_then(|m| mats.get(m as usize))
            .map(|m| m.name.as_str())
            .unwrap_or("");
        let raw = read_primitive(bytes, mi, pi).unwrap();
        let mut pos: Vec<[f32; 3]> = raw
            .attribute("POSITION")
            .unwrap()
            .chunks_exact(3)
            .map(|c| [c[0], c[1], c[2]])
            .collect();
        for (t, chans) in raw.targets.iter().enumerate() {
            let w = weight(names.get(t).copied().unwrap_or(""));
            if w == 0.0 {
                continue;
            }
            if let Some(c) = chans.iter().find(|c| c.name == "POSITION") {
                for (&i, dv) in c.deltas.indices.iter().zip(&c.deltas.values) {
                    for k in 0..3 {
                        pos[i as usize][k] += dv[k] * w;
                    }
                }
            }
        }
        let alpha: Vec<u8> = raw
            .attribute("COLOR_0")
            .map(|c| {
                c.chunks_exact(4)
                    .map(|c| (c[3] * 255.0).round() as u8)
                    .collect()
            })
            .unwrap_or_default();
        let crown = |v: usize| alpha.get(v) == Some(&CROWN_ALPHA);
        let marked = |v: usize| {
            alpha
                .get(v)
                .is_some_and(|&a| (SOFT_ALPHA..=CROWN_ALPHA).contains(&a))
        };
        let idx = raw.indices.clone();
        let mut kind = vec![
            if material.starts_with("skin") {
                SKIN
            } else {
                NONE
            };
            pos.len()
        ];
        if material == "skin" && (0..pos.len()).any(crown) {
            let mut piece: Vec<usize> = (0..pos.len()).collect();
            for t in idx.chunks_exact(3) {
                for e in 0..3 {
                    let (a, b) = (t[e] as usize, t[(e + 1) % 3] as usize);
                    if marked(a) && marked(b) {
                        let (ra, rb) = (find(&mut piece, a), find(&mut piece, b));
                        piece[ra] = rb;
                    }
                }
            }
            let ids: Vec<usize> = (0..pos.len()).filter(|&v| marked(v)).collect();
            let middle = ids.iter().map(|&v| pos[v][1]).sum::<f32>() / ids.len() as f32;
            let mut sums: std::collections::HashMap<usize, (f32, usize)> = Default::default();
            for &v in &ids {
                let e = sums.entry(find(&mut piece, v)).or_default();
                e.0 += pos[v][1];
                e.1 += 1;
            }
            for &v in &ids {
                let (sy, n) = sums[&find(&mut piece, v)];
                kind[v] = if sy / n as f32 > middle {
                    if crown(v) {
                        CROWN
                    } else {
                        GUM
                    }
                } else {
                    OTHER
                };
            }
        }
        if kind.iter().all(|&k| k == NONE) {
            continue;
        }
        let proj: Vec<[f32; 3]> = pos
            .iter()
            .map(|q| {
                let s = d / (cam_z - q[2]);
                [(q[0] - target[0]) * s, (q[1] - target[1]) * s, q[2] - cam_z]
            })
            .collect();
        drawn.push((proj, idx, kind));
    }
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    for (p, _, k) in &drawn {
        for (q, &kk) in p.iter().zip(k) {
            if kk == GUM || kk == CROWN {
                for a in 0..2 {
                    lo[a] = lo[a].min(q[a]);
                    hi[a] = hi[a].max(q[a]);
                }
            }
        }
    }
    assert!(lo[0] < hi[0], "no upper teeth");
    let (x0, y0) = (0.5 * (lo[0] + hi[0]) - HALF, lo[1] - 0.005);
    let (w, h) = (
        ((2.0 * HALF) / PIXEL).round() as usize,
        ((hi[1] + 0.005 - y0) / PIXEL) as usize,
    );
    let mut depth = vec![f32::MIN; w * h];
    let mut label = vec![NONE; w * h];
    let draw = |depth: &mut [f32], label: &mut [u8], which: &dyn Fn(u8) -> bool| {
        for (p, idx, kind) in &drawn {
            for t in idx.chunks_exact(3) {
                let k = kind[t[0] as usize];
                if !which(k) {
                    continue;
                }
                let [a, b, c] = [p[t[0] as usize], p[t[1] as usize], p[t[2] as usize]];
                let area = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]);
                if area.abs() < 1e-14 {
                    continue;
                }
                let i0 = ((a[0].min(b[0]).min(c[0]) - x0) / PIXEL).floor().max(0.0) as usize;
                let i1 = ((a[0].max(b[0]).max(c[0]) - x0) / PIXEL)
                    .ceil()
                    .clamp(0.0, w as f32) as usize;
                let j0 = ((a[1].min(b[1]).min(c[1]) - y0) / PIXEL).floor().max(0.0) as usize;
                let j1 = ((a[1].max(b[1]).max(c[1]) - y0) / PIXEL)
                    .ceil()
                    .clamp(0.0, h as f32) as usize;
                for j in j0..j1 {
                    for i in i0..i1 {
                        let (x, y) = (x0 + (i as f32 + 0.5) * PIXEL, y0 + (j as f32 + 0.5) * PIXEL);
                        let w1 = ((x - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (y - a[1])) / area;
                        let w2 = ((b[0] - a[0]) * (y - a[1]) - (x - a[0]) * (b[1] - a[1])) / area;
                        let w0 = 1.0 - w1 - w2;
                        if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                            continue;
                        }
                        let z = a[2] * w0 + b[2] * w1 + c[2] * w2;
                        let q = j * w + i;
                        if z > depth[q] {
                            depth[q] = z;
                            label[q] = k;
                        }
                    }
                }
            }
        }
    };
    draw(&mut depth, &mut label, &|k| k != SKIN && k != NONE);
    let bare = label.clone();
    draw(&mut depth, &mut label, &|k| k == SKIN);
    let mut sums = [(0u32, 0u32); BANDS];
    for q in 0..w * h {
        let b = ((q % w) * BANDS / w).min(BANDS - 1);
        sums[b].0 += (bare[q] == GUM) as u32;
        sums[b].1 += (label[q] == GUM) as u32;
    }
    let (all_bare, all_seen) = sums.iter().fold((0, 0), |(b, s), c| (b + c.0, s + c.1));
    (
        sums.iter()
            .map(|&(b, s)| (b >= BAND_MIN).then(|| s as f32 / b as f32))
            .collect(),
        all_seen as f32 / all_bare.max(1) as f32,
    )
}

#[test]
fn snarl_gum_shipped() {
    let Some(dir) = std::env::var_os("FACE2_DIR").map(PathBuf::from) else {
        eprintln!("snarl_gum_shipped: FACE2_DIR unset; skipped");
        return;
    };
    let mut fails = Vec::new();
    for who in ["hero-man", "athlete", "heavy", "person-1113-01"] {
        for tag in ["makehuman", "4eb161b"] {
            let Ok(bytes) = std::fs::read(dir.join(format!("{who}-game-{tag}.glb"))) else {
                continue;
            };
            let (bands, whole) = snarl_view(&bytes);
            let shown: Vec<String> = bands
                .iter()
                .map(|b| b.map_or("  -  ".into(), |b| format!("{b:.3}")))
                .collect();
            eprintln!("snarl {who} {tag}: {whole:.3} [{}]", shown.join(" "));
            // hlab's own numbers (7bfa34732's test on these files).
            let want: Option<(f32, [f32; 8])> = match (who, tag) {
                ("hero-man", "4eb161b") => Some((
                    0.243,
                    [0.218, 0.246, 0.162, 0.238, 0.284, 0.221, 0.297, 0.266],
                )),
                ("hero-man", "makehuman") => Some((
                    0.288,
                    [0.260, 0.387, 0.276, 0.296, 0.295, 0.221, 0.297, 0.266],
                )),
                _ => None,
            };
            if let Some((ww, wb)) = want {
                let ok = (whole - ww).abs() < 0.002
                    && bands
                        .iter()
                        .zip(wb)
                        .all(|(b, x)| b.is_some_and(|b| (b - x).abs() < 0.002));
                if !ok {
                    fails.push(format!(
                        "{who} {tag}: {whole:.3} {shown:?}, hlab {ww} {wb:?}"
                    ));
                }
            }
        }
    }
    assert!(
        fails.is_empty(),
        "the port no longer matches hlab: {fails:#?}"
    );
}
