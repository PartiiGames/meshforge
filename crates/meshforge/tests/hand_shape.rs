//! Hand weights against body shape far from the hand (hlab report
//! 2026-11-29: the heavy man's grip_fist moved 2.08° at RightIndex2 after
//! only hips/waist/stomach changed). Each body is weighted as given and
//! after an edit that leaves every hand vertex where it was (a waist and
//! hip bulge, a rigid shift of the whole body, the lowest vertex 4 mm lower: a taller bounding box), and
//! the hand rows are compared: the largest weight change on a hand vertex
//! and how many hand vertices move by more than 1e-3 / 1e-2.
//!
//! CC0 bodies (testdata/cc0) always; hlab's baseline bodies (hlab data,
//! never committed) from `MESHFORGE_BASELINE` when present (fails when it is
//! set but empty). Numbers only. Run with
//! `cargo test --release --features gltf --test hand_shape -- --nocapture --ignored`.
#![cfg(feature = "gltf")]
#![allow(clippy::needless_range_loop)]

mod common;

use common::humanoid::{find, jpos};
use common::{cc0_body, cc0_dir, flat};
use meshforge::io::gltf::{import_with, ImportOptions};
use meshforge::weights::{auto_weights_with, AutoWeightsOptions, Influences4, TriMeshRef};
use meshforge::{Point3, Skeleton};
use std::path::PathBuf;

struct Body {
    name: String,
    pos: Vec<Point3>,
    tris: Vec<[u32; 3]>,
    skel: Skeleton,
}

fn glb(name: &str, bytes: &[u8]) -> Body {
    let (scene, _) = import_with(bytes, &ImportOptions::default(), None).unwrap();
    let o = scene
        .objects
        .iter()
        .find(|o| o.mesh.skin_weights().is_some())
        .unwrap();
    let m = &o.mesh;
    let mut tris = Vec::new();
    for f in m.faces() {
        let vs: Vec<u32> = m.face_vertices(f).map(|v| v.index() as u32).collect();
        for t in 1..vs.len() - 1 {
            tris.push([vs[0], vs[t], vs[t + 1]]);
        }
    }
    Body {
        name: name.into(),
        pos: m.positions().to_vec(),
        tris,
        skel: scene.skeletons[o.skeleton.unwrap()].clone(),
    }
}

fn bodies() -> Vec<Body> {
    let mut v = Vec::new();
    if cc0_dir().join("body_game.obj").exists() {
        for tier in ["game", "full"] {
            let b = cc0_body(tier);
            v.push(Body {
                name: format!("cc0/{tier}"),
                pos: b.positions,
                tris: b.tris,
                skel: b.skel,
            });
        }
    }
    let nc = v.len();
    let set = std::env::var_os("MESHFORGE_BASELINE");
    let r = set.clone().map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
            .join("NonCloud/PAZA/Projects/humanoid-lab/out/modelii-baseline")
    });
    for hero in ["hero-man", "hero-woman"] {
        if let Ok(b) = std::fs::read(r.join(hero).join("game/body.glb")) {
            v.push(glb(&format!("{hero}/game"), &b));
        }
    }
    eprintln!("hand_shape: {nc} CC0 bodies, {} hlab bodies from {}", v.len() - nc, r.display());
    assert!(set.is_none() || v.len() > nc, "MESHFORGE_BASELINE set but no hlab body in it");
    v
}

fn smooth01(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Waist and hips `amount` wider (radially about the hips joint's vertical
/// axis), fading out over 8 cm above the chest and below the hips and
/// beyond 22 cm from the axis.
fn waist(b: &Body, amount: f32) -> Vec<Point3> {
    let s = &b.skel;
    let hips = jpos(s, find(s, "Hips").unwrap());
    let top = find(s, "Spine2")
        .or(find(s, "Spine1"))
        .map(|j| jpos(s, j)[1])
        .unwrap_or(hips[1] + 0.3);
    let (y0, y1) = (hips[1] - 0.12, top);
    b.pos
        .iter()
        .map(|&p| {
            let fy = smooth01((p[1] - (y0 - 0.08)) / 0.08) * smooth01(((y1 + 0.08) - p[1]) / 0.08);
            let (dx, dz) = (p[0] - hips[0], p[2] - hips[2]);
            let r = (dx * dx + dz * dz).sqrt();
            let fr = smooth01((0.22 - r) / 0.06);
            let k = amount * fy * fr;
            if k == 0.0 {
                return p;
            }
            [p[0] + dx * k, p[1], p[2] + dz * k]
        })
        .collect()
}

/// Hand vertices: any weight on a joint at or below a `*Hand`.
fn hand_mask(s: &Skeleton, w: &[Influences4]) -> Vec<bool> {
    let in_hand: Vec<bool> = (0..s.len())
        .map(|j| {
            let mut q = Some(j as u16);
            while let Some(i) = q {
                let n = &s.bones[i as usize].name;
                if n.ends_with("LeftHand") || n.ends_with("RightHand") {
                    return true;
                }
                q = s.bones[i as usize].parent;
            }
            false
        })
        .collect();
    w.iter()
        .map(|r| (0..4).any(|k| r.1[k] > 0.0 && in_hand[r.0[k] as usize]))
        .collect()
}

fn dense(r: &Influences4, nj: usize) -> Vec<f32> {
    let mut d = vec![0f32; nj];
    for k in 0..4 {
        d[r.0[k] as usize] += r.1[k];
    }
    d
}

/// (max |Δw|, vertices > 1e-3, vertices > 1e-2, hand vertices).
fn diff(s: &Skeleton, a: &[Influences4], b: &[Influences4], mask: &[bool]) -> (f32, usize, usize, usize) {
    let nj = s.len();
    let (mut mx, mut n3, mut n2, mut nh) = (0f32, 0, 0, 0);
    for v in 0..a.len() {
        if !mask[v] {
            continue;
        }
        nh += 1;
        let (da, db) = (dense(&a[v], nj), dense(&b[v], nj));
        let m = da.iter().zip(&db).map(|(x, y)| (x - y).abs()).fold(0f32, f32::max);
        mx = mx.max(m);
        n3 += (m > 1e-3) as usize;
        n2 += (m > 1e-2) as usize;
    }
    (mx, n3, n2, nh)
}

#[test]
#[ignore]
fn hand_weights_vs_far_shape() {
    let bs = bodies();
    let profiles: Vec<(&str, AutoWeightsOptions)> = vec![
        ("default", AutoWeightsOptions::hlab()),
        ("preset", AutoWeightsOptions::for_correctives_runtime()),
        (
            "heat+twist (no finger pass)",
            AutoWeightsOptions {
                finger_blend: 0.0,
                ..AutoWeightsOptions::hlab()
            },
        ),
    ];
    for b in &bs {
        let idx = flat(&b.tris);
        let w0 = auto_weights_with(&TriMeshRef::new(&b.pos, &idx), &b.skel, &AutoWeightsOptions::hlab())
            .unwrap()
            .weights;
        let mask = hand_mask(&b.skel, &w0);
        let wp = waist(b, 0.06);
        let wbig = waist(b, 0.25);
        let moved_hand = (0..b.pos.len()).filter(|&v| mask[v] && wp[v] != b.pos[v]).count();
        let moved = (0..b.pos.len()).filter(|&v| wp[v] != b.pos[v]).count();
        let dmax = |only_hand: bool| {
            (0..b.pos.len())
                .filter(|&v| !only_hand || mask[v])
                .map(|v| meshforge::math::length(meshforge::math::sub(wp[v], b.pos[v])))
                .fold(0f32, f32::max)
        };
        eprintln!(
            "{}: waist edit max move {:.1} mm, on the hand {:.4} mm; hips at {:?}",
            b.name,
            dmax(false) * 1e3,
            dmax(true) * 1e3,
            jpos(&b.skel, find(&b.skel, "Hips").unwrap())
        );
        // The foot vertex farthest down.
        let foot = (0..b.pos.len())
            .min_by(|&x, &y| b.pos[x][1].total_cmp(&b.pos[y][1]))
            .unwrap();
        let mut fp = b.pos.clone();
        fp[foot][1] -= 0.004;
        let diag = |p: &[Point3]| {
            let mut lo = [f32::MAX; 3];
            let mut hi = [f32::MIN; 3];
            for q in p {
                for k in 0..3 {
                    lo[k] = lo[k].min(q[k]);
                    hi[k] = hi[k].max(q[k]);
                }
            }
            meshforge::math::length(meshforge::math::sub(hi, lo))
        };
        eprintln!(
            "{}: bbox diagonal {:.4} m; waist edit {:.4} m; foot edit {:.4} m",
            b.name,
            diag(&b.pos),
            diag(&wp),
            diag(&fp)
        );
        let shift: Vec<Point3> = b.pos.iter().map(|p| [p[0] + 0.0123, p[1], p[2] - 0.0071]).collect();
        let mut sskel = b.skel.clone();
        for bone in sskel.bones.iter_mut() {
            bone.bind[12] += 0.0123;
            bone.bind[14] -= 0.0071;
        }
        eprintln!(
            "{}: {} hand vertices; waist edit moves {moved} vertices ({moved_hand} on the hand)",
            b.name,
            mask.iter().filter(|&&m| m).count()
        );
        for (pn, o) in &profiles {
            let run = |p: &[Point3], s: &Skeleton| {
                auto_weights_with(&TriMeshRef::new(p, &idx), s, o).unwrap().weights
            };
            let base = run(&b.pos, &b.skel);
            for (en, w) in [
                ("waist+hips 6%", run(&wp, &b.skel)),
                ("waist+hips 25%", run(&wbig, &b.skel)),
                ("lowest vertex 4 mm down", run(&fp, &b.skel)),
                ("rigid shift 14 mm", run(&shift, &sskel)),
            ] {
                let (mx, n3, n2, nh) = diff(&b.skel, &base, &w, &mask);
                eprintln!(
                    "  {pn:<28} {en:<22} max |dw| {mx:.2e}  >1e-3 {n3}  >1e-2 {n2}  (of {nh})"
                );
            }
        }
    }
}
