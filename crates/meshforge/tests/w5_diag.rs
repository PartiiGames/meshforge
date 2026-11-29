//! W5 diagnostics on hlab's baseline (all-rights-reserved, never committed;
//! skips when absent). Numbers only, printed to stderr: why vertices are
//! unattached, which vertices set the fist minimum. Run with
//! `MESHFORGE_BASELINE=<dir> cargo test --release --features gltf --test w5_diag -- --nocapture --ignored`.
#![cfg(feature = "gltf")]
#![allow(clippy::needless_range_loop)]

#[path = "support/blender_weights.rs"]
mod blender_weights;
#[path = "support/correctives.rs"]
mod correctives;
#[path = "support/gltf_anim.rs"]
mod gltf_anim;
#[path = "support/rebuild.rs"]
mod rebuild;

use meshforge::io::gltf::{import_with, ImportOptions};
use meshforge::math::{length, sub};
use meshforge::weights::bvh::Bvh;
use meshforge::weights::skeleton_roles::{default_roles, Rig};
use meshforge::weights::weld::{extract, weld, Shells};
use meshforge::weights::TriMeshRef;
use meshforge::Point3;
use std::collections::BTreeMap;
use std::path::PathBuf;

fn root() -> PathBuf {
    std::env::var_os("MESHFORGE_BASELINE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join("NonCloud/PAZA/Projects/humanoid-lab/out/modelii-baseline")
        })
}

/// (part name, first vertex, count) from the scene extras.
fn parts(g: &gltf_anim::Glb) -> Vec<(String, usize, usize)> {
    g.json["scenes"][0]["extras"]["hlab_baseline"]["skin_and_base_layer"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|p| {
                    (
                        p["part"].as_str().unwrap_or("").to_string(),
                        p["first_vertex"].as_u64().unwrap_or(0) as usize,
                        p["vertices"].as_u64().unwrap_or(0) as usize,
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

#[test]
#[ignore]
fn w5_unattached_why() {
    let r = root();
    for f in [
        "hero-man/game/body.glb",
        "hero-man/body_full.glb",
        "hero-man/phone/body.glb",
        "hero-woman/body_full.glb",
        "hero-woman/game/body.glb",
        "hero-woman/phone/body.glb",
    ] {
        let Ok(bytes) = std::fs::read(r.join(f)) else {
            continue;
        };
        let g = gltf_anim::Glb::parse(&bytes).unwrap();
        let pr = parts(&g);
        let (scene, _) = import_with(&bytes, &ImportOptions::default(), None).unwrap();
        let o = scene
            .objects
            .iter()
            .find(|o| o.mesh.skin_weights().is_some())
            .unwrap();
        let skel = &scene.skeletons[o.skeleton.unwrap()];
        let m = &o.mesh;
        let pos: Vec<Point3> = m.positions().to_vec();
        let mut idx = Vec::new();
        for fc in m.faces() {
            let vs: Vec<u32> = m.face_vertices(fc).map(|v| v.index() as u32).collect();
            for t in 1..vs.len() - 1 {
                idx.extend([vs[0], vs[t], vs[t + 1]]);
            }
        }
        let part_of = |v: usize| {
            pr.iter()
                .find(|p| v >= p.1 && v < p.1 + p.2)
                .map(|p| {
                    if p.0 == "skin" {
                        "skin".to_string()
                    } else {
                        p.0.replace("garment_mh_", "").replace("-crowd", "")
                    }
                })
                .unwrap_or_else(|| "?".into())
        };
        let wd = weld(&TriMeshRef::new(&pos, &idx), 1e-5);
        let sh = Shells::new(&wd.positions, &wd.tris);
        // Shell summary: size and parts.
        let mut shell_info: Vec<(usize, usize, BTreeMap<String, usize>)> = (0..sh.count())
            .map(|s| (s, sh.vertex_count[s] as usize, BTreeMap::new()))
            .collect();
        for (wv, &src) in wd.vert_src.iter().enumerate() {
            let s = sh.vert_shell[wv];
            if s != u32::MAX {
                *shell_info[s as usize]
                    .2
                    .entry(part_of(src as usize))
                    .or_default() += 1;
            }
        }
        shell_info.sort_by_key(|x| std::cmp::Reverse(x.1));
        eprintln!(
            "\n=== {f}: {} in verts, {} welded, {} shells, dropped tris {}",
            pos.len(),
            wd.positions.len(),
            sh.count(),
            wd.dropped_triangles
        );
        for (s, n, p) in shell_info.iter().take(12) {
            let vs: Vec<usize> = (0..wd.positions.len())
                .filter(|&v| sh.vert_shell[v] == *s as u32)
                .collect();
            let mut lo = [f32::MAX; 3];
            let mut hi = [f32::MIN; 3];
            for &v in &vs {
                for k in 0..3 {
                    lo[k] = lo[k].min(wd.positions[v][k]);
                    hi[k] = hi[k].max(wd.positions[v][k]);
                }
            }
            let _ = p;
            eprintln!(
                "  shell {s}: {n} v, area {:.4}, box {lo:.3?}..{hi:.3?}",
                sh.area[*s]
            );
        }
        // Where shell-1 skin sits (y range), and the bone segments of note.
        if let Some((s1, _, _)) = shell_info.get(1) {
            let ys: Vec<f32> = (0..wd.positions.len())
                .filter(|&v| {
                    sh.vert_shell[v] == *s1 as u32 && part_of(wd.vert_src[v] as usize) == "skin"
                })
                .map(|v| wd.positions[v][1])
                .collect();
            if !ys.is_empty() {
                eprintln!(
                    "  2nd shell skin y range {:.3}..{:.3}",
                    ys.iter().copied().fold(f32::MAX, f32::min),
                    ys.iter().copied().fold(f32::MIN, f32::max)
                );
            }
        }
        let body_shell = sh.largest().unwrap();
        {
            let rig = Rig::new(skel, &default_roles(skel));
            if !rig.hair.is_empty() {
                for s in 0..sh.count() {
                    let tri_ids = sh.shell_tris(s);
                    let (mut hair, mut total, mut strong) = (0, 0, 0);
                    for &t in tri_ids {
                        let p = wd.positions[wd.tris[t as usize][0] as usize];
                        let db = rig
                            .bones
                            .iter()
                            .map(|b| b.closest(p).1)
                            .fold(f32::INFINITY, f32::min);
                        let dh = rig
                            .hair
                            .iter()
                            .map(|h| h.project(p).2)
                            .fold(f32::INFINITY, f32::min);
                        total += 1;
                        if dh < db {
                            hair += 1;
                        }
                        if dh < 0.25 * db {
                            strong += 1;
                        }
                    }
                    eprintln!("  hair test shell {s}: {hair}/{total} nearer hair, {strong} with dh2 < db2/4");
                }
            }
        }
        {
            let rig = Rig::new(skel, &default_roles(skel));
            let all = Bvh::new(&wd.positions, &wd.tris);
            let par = |q: Point3| {
                let mut n = 0;
                let mut t = 0.0;
                while let Some(h) = all.intersect_closest(q, [0.31, 0.93, 0.19], t, 10.0) {
                    n += 1;
                    t = h.t + 1e-6;
                    if n > 99 {
                        break;
                    }
                }
                n % 2 == 1
            };
            for b in &rig.bones {
                let nm = skel.bones[b.joint as usize]
                    .name
                    .trim_start_matches("mixamorig:");
                if [
                    "Head",
                    "Jaw",
                    "Neck",
                    "hl_neck02",
                    "hl_neck03",
                    "LeftToeBase",
                    "LeftFoot",
                    "LeftHandIndex3",
                    "LeftHandThumb3",
                ]
                .contains(&nm)
                {
                    eprintln!(
                        "  bone {nm}: a {:?} in={} b {:?} in={} len {:.1}mm",
                        b.a,
                        par(b.a),
                        b.b,
                        par(b.b),
                        1e3 * b.len()
                    );
                }
            }
            let kids: Vec<&str> = skel
                .bones
                .iter()
                .filter(|x| {
                    x.parent.is_some_and(|p| {
                        skel.bones[p as usize].name.ends_with(":Head")
                            || skel.bones[p as usize].name == "Head"
                    })
                })
                .map(|x| x.name.as_str())
                .collect();
            eprintln!("  Head children: {kids:?}");
        }
        let body = extract(&wd.positions, &wd.tris, sh.shell_tris(body_shell));
        let mut rig = Rig::new(skel, &default_roles(skel));
        let bvh = Bvh::new(&body.positions, &body.tris);
        if std::env::var_os("W5_NOFIT").is_none() {
            rig.fit_leaf_bones(&bvh, 0.75);
        }
        // Incident triangles per local vertex.
        let mut inc: Vec<Vec<u32>> = vec![Vec::new(); body.positions.len()];
        for (t, tri) in body.tris.iter().enumerate() {
            for &v in tri {
                inc[v as usize].push(t as u32);
            }
        }
        let jname = |j: u16| {
            skel.bones[j as usize]
                .name
                .trim_start_matches("mixamorig:")
                .to_string()
        };
        let mut by_bone: BTreeMap<String, usize> = BTreeMap::new();
        let mut by_cause: BTreeMap<&str, usize> = BTreeMap::new();
        let mut unatt = 0;
        let mut ex = 0;
        for b in &rig.bones {
            let nm = jname(b.joint);
            if [
                "Head",
                "Jaw",
                "LeftToeBase",
                "LeftHandThumb3",
                "LeftHandIndex3",
            ]
            .contains(&nm.as_str())
            {
                eprintln!("  fitted {nm}: len {:.1}mm", 1e3 * b.len());
            }
        }
        // Vertex normals (area weighted) for the inward ray offset.
        let mut nrm = vec![[0f32; 3]; body.positions.len()];
        for t in &body.tris {
            let [a, b2, c2] = t.map(|i| body.positions[i as usize]);
            let f = meshforge::math::cross(sub(b2, a), sub(c2, a));
            for &i in t {
                for k in 0..3 {
                    nrm[i as usize][k] += f[k];
                }
            }
        }
        let diag = {
            let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
            for q in &body.positions {
                for k in 0..3 {
                    lo[k] = lo[k].min(q[k]);
                    hi[k] = hi[k].max(q[k]);
                }
            }
            length(sub(hi, lo))
        };
        let eps: f32 = std::env::var("W5_EPS")
            .ok()
            .and_then(|x| x.parse().ok())
            .unwrap_or(5e-4)
            * diag;
        let eyes: Vec<Point3> = skel
            .bones
            .iter()
            .filter(|b| b.name.ends_with("Eye"))
            .map(|b| [b.bind[12], b.bind[13], b.bind[14]])
            .collect();
        let jawp = skel
            .bones
            .iter()
            .find(|b| b.name.ends_with(":Jaw"))
            .map(|b| [b.bind[12], b.bind[13], b.bind[14]])
            .unwrap();
        for v in 0..body.positions.len() {
            let n = meshforge::math::normalize(nrm[v]);
            let p0 = body.positions[v];
            let p = [p0[0] - eps * n[0], p0[1] - eps * n[1], p0[2] - eps * n[2]];
            let mut near: Vec<(f32, usize)> = rig
                .bones
                .iter()
                .enumerate()
                .map(|(i, b)| (b.closest(p).1, i))
                .collect();
            near.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut ok = false;
            for &(_, bi) in near.iter().take(6) {
                let b = &rig.bones[bi];
                let (t, _) = b.closest(p);
                let c = [
                    b.a[0] + (b.b[0] - b.a[0]) * t,
                    b.a[1] + (b.b[1] - b.a[1]) * t,
                    b.a[2] + (b.b[2] - b.a[2]) * t,
                ];
                if !bvh.intersect_any(p, sub(c, p), 1e-4, 1.0 - 1e-3) {
                    ok = true;
                    break;
                }
            }
            if ok {
                continue;
            }
            unatt += 1;
            let src = wd.vert_src[body.vert_of[v] as usize] as usize;
            let b = &rig.bones[near[0].1];
            let nb = jname(b.joint);
            let region = if eyes.iter().any(|&e| length(sub(p0, e)) < 0.03) {
                "eye socket/lids"
            } else if length(sub(p0, jawp)) < 0.06 && p0[2] > jawp[2] {
                "mouth/lips"
            } else if nb.contains("Toe") || nb.contains("Foot") {
                "foot/toes"
            } else if nb.contains("Hand") {
                "fingers"
            } else if nb.contains("neck") || nb == "Neck" {
                "neck"
            } else {
                "other"
            };
            let _ = src;
            *by_bone.entry(format!("{region}:{nb}")).or_default() += 1;
            // Cause for the nearest bone: first hit incident (self) or not; is
            // the bone point outside the mesh (ray parity from c)?
            let (t, d2) = b.closest(p);
            let c = [
                b.a[0] + (b.b[0] - b.a[0]) * t,
                b.a[1] + (b.b[1] - b.a[1]) * t,
                b.a[2] + (b.b[2] - b.a[2]) * t,
            ];
            let hit = bvh.intersect_closest(p, sub(c, p), 1e-4, 1.0).unwrap();
            let selfhit = inc[v].contains(&hit.tri);
            // Count hits along p->c (parity): odd = bone point is outside of the surface region.
            let mut n = 0;
            let mut tt = 1e-4;
            while let Some(h) = bvh.intersect_closest(p, sub(c, p), tt, 1.0) {
                n += 1;
                tt = h.t + 1e-6;
                if n > 50 {
                    break;
                }
            }
            if std::env::var("W5_DUMP").is_ok_and(|d| d == format!("{region}:{nb}")) && v % 5 == 0 {
                let hp = [
                    p[0] + hit.t * (c[0] - p[0]),
                    p[1] + hit.t * (c[1] - p[1]),
                    p[2] + hit.t * (c[2] - p[2]),
                ];
                eprintln!("   H v=({:.3},{:.3},{:.3}) c=({:.3},{:.3},{:.3}) hit=({:.3},{:.3},{:.3}) n={n}", p[0], p[1], p[2], c[0], c[1], c[2], hp[0], hp[1], hp[2]);
            }
            let cause = if selfhit {
                "self (incident tri)"
            } else if hit.t * d2.sqrt() < 0.002 {
                "near hit <2mm"
            } else if n % 2 == 1 {
                "odd crossings (bone pt outside?)"
            } else {
                "even crossings (fold/other limb)"
            };
            *by_cause.entry(cause).or_default() += 1;
            if ex < 6 && !selfhit {
                ex += 1;
                eprintln!(
                    "   ex v{v} {} nearest {} d={:.1}mm hit t={:.3} ({:.1}mm) crossings {n}",
                    part_of(src),
                    jname(b.joint),
                    1e3 * d2.sqrt(),
                    hit.t,
                    1e3 * hit.t * d2.sqrt()
                );
            }
        }
        eprintln!(
            "  body shell {} v; unattached {unatt} ({:.1}%)",
            body.positions.len(),
            100.0 * unatt as f32 / body.positions.len() as f32
        );
        eprintln!("  causes: {by_cause:?}");
        let mut bb: Vec<_> = by_bone.into_iter().collect();
        bb.sort_by_key(|x| std::cmp::Reverse(x.1));
        eprintln!("  by part:nearest bone: {:?}", &bb[..bb.len().min(25)]);
        let _ = length([0.0; 3]);
    }
}

mod common;
use common::humanoid::{jpos, knuckle_masks, palm_dir};
use meshforge::math::Mat4;
use meshforge::weights::metrics::{polyline_distance, skin_lbs};
use meshforge::weights::{auto_weights_with, AutoWeightsOptions, Influences4};

/// Every skinned object merged: positions, triangles, weights, skeleton.
fn load_body(
    bytes: &[u8],
) -> (
    Vec<Point3>,
    Vec<[u32; 3]>,
    Vec<Influences4>,
    meshforge::Skeleton,
) {
    let (scene, _) = import_with(bytes, &ImportOptions::default(), None).unwrap();
    let o = scene
        .objects
        .iter()
        .find(|o| o.mesh.skin_weights().is_some())
        .unwrap();
    let skel = scene.skeletons[o.skeleton.unwrap()].clone();
    let m = &o.mesh;
    let (j, w) = m.skin_weights().unwrap().to_fixed4();
    let mut tris = Vec::new();
    for f in m.faces() {
        let vs: Vec<u32> = m.face_vertices(f).map(|v| v.index() as u32).collect();
        for t in 1..vs.len() - 1 {
            tris.push([vs[0], vs[t], vs[t + 1]]);
        }
    }
    (
        m.positions().to_vec(),
        tris,
        j.into_iter().zip(w).collect(),
        skel,
    )
}

pub fn clip_frames(g: &gltf_anim::Glb, name: &str, s: &meshforge::Skeleton) -> Vec<Vec<Mat4>> {
    let names = g.animation_names();
    let Some(ai) = names.iter().position(|n| n == name) else {
        return Vec::new();
    };
    let dur = g.duration(ai).unwrap_or(0.0);
    let nodes = g.node_names();
    (0..9)
        .filter_map(|k| {
            let world = g.world_at(Some(ai), dur * k as f32 / 8.0)?;
            Some(
                s.bones
                    .iter()
                    .map(|b| {
                        nodes
                            .iter()
                            .position(|n| *n == b.name)
                            .map(|i| world[i])
                            .unwrap_or(b.bind)
                    })
                    .collect(),
            )
        })
        .collect()
}

#[test]
#[ignore]
fn w5_fist_why() {
    let r = root();
    let clip = std::env::var("W5_CLIP").unwrap_or_else(|_| "test_fist_curl".into());
    for f in [
        "hero-man/game/body.glb",
        "hero-woman/game/body.glb",
        "hero-woman/phone/body.glb",
        "hero-man/body_full.glb",
    ] {
        let Ok(bytes) = std::fs::read(r.join(f)) else {
            continue;
        };
        let g = gltf_anim::Glb::parse(&bytes).unwrap();
        let (pos, tris, wa, skel) = load_body(&bytes);
        let idx: Vec<u32> = tris.iter().flatten().copied().collect();
        let wb = auto_weights_with(
            &TriMeshRef::new(&pos, &idx),
            &skel,
            &AutoWeightsOptions::default(),
        )
        .unwrap()
        .weights;
        let frames = clip_frames(&g, &clip, &skel);
        let jn = |j: u16| {
            skel.bones[j as usize]
                .name
                .trim_start_matches("mixamorig:")
                .replace("Hand", "")
        };
        let row = |w: &Influences4| {
            (0..4)
                .filter(|&k| w.1[k] > 0.004)
                .map(|k| format!("{}:{:.2}", jn(w.0[k]), w.1[k]))
                .collect::<Vec<_>>()
                .join(" ")
        };
        eprintln!(
            "\n=== {f} clip {clip} (has F4 tip: {})",
            skel.bones.iter().any(|b| b.name.ends_with("HandIndex4"))
        );
        for (col, w) in [("A", &wa), ("B", &wb)] {
            // Worst frame / vertex over both hands.
            let mut all: Vec<(f32, usize, &str, &str, usize, f32, f32)> = Vec::new();
            for (fi, pose) in frames.iter().enumerate() {
                let q = skin_lbs(&pos, w, &skel, pose);
                for side in ["Left", "Right"] {
                    for (finger, mask, rest, pc) in knuckle_masks(&pos, &skel, side, pose) {
                        let chain: Vec<usize> = std::iter::once(format!("{side}Hand"))
                            .chain((1..=4).map(|k| format!("{side}Hand{finger}{k}")))
                            .filter_map(|n| common::humanoid::find(&skel, &n))
                            .collect();
                        let palm = palm_dir(&skel, side, &chain).unwrap();
                        for v in 0..pos.len() {
                            if !mask[v] {
                                continue;
                            }
                            let d0 = polyline_distance(&rest, pos[v]);
                            let ratio = polyline_distance(&pc, q[v]) / d0;
                            // Which joint is nearest along the finger, and the axial
                            // position relative to the last polyline point.
                            let kn = (0..rest.len())
                                .min_by(|&a, &b| {
                                    length(sub(pos[v], rest[a]))
                                        .total_cmp(&length(sub(pos[v], rest[b])))
                                })
                                .unwrap();
                            let dir = meshforge::math::normalize(sub(
                                rest[rest.len() - 1],
                                rest[rest.len() - 2],
                            ));
                            let beyond =
                                meshforge::math::dot(sub(pos[v], rest[rest.len() - 1]), dir);
                            let palm_off = meshforge::math::dot(sub(pos[v], rest[kn]), palm);
                            let _ = jpos;
                            all.push((
                                ratio,
                                v,
                                side,
                                finger,
                                kn + 1,
                                beyond * 1e3,
                                palm_off * 1e3,
                            ));
                            let _ = fi;
                        }
                    }
                }
            }
            all.sort_by(|a, b| a.0.total_cmp(&b.0));
            all.dedup_by_key(|x| x.1);
            eprintln!(" {col}: worst vertices (ratio, v, side, finger, nearest joint k, mm beyond last chain pt, mm palmward):");
            for x in all.iter().take(10) {
                eprintln!(
                    "   {:.3} v{} {} {} J{} beyond {:+.1} palm {:+.1} | A[{}] B[{}]",
                    x.0,
                    x.1,
                    x.2,
                    x.3,
                    x.4,
                    x.5,
                    x.6,
                    row(&wa[x.1]),
                    row(&wb[x.1])
                );
            }
            let n_beyond = all.iter().filter(|x| x.5 > 0.0).count();
            eprintln!("   mask vertices (all frames, dedup) {} of which beyond the last chain point: {n_beyond}", all.len());
        }
    }
}

/// Palm side per finger: the test helper's, the library's (`Rig::finger_palm`)
/// and the clip's actual curl direction (where the fingertip goes).
#[test]
#[ignore]
fn w5_palm_side() {
    let r = root();
    for f in ["hero-man/game/body.glb", "hero-woman/game/body.glb"] {
        let Ok(bytes) = std::fs::read(r.join(f)) else {
            continue;
        };
        let g = gltf_anim::Glb::parse(&bytes).unwrap();
        let (_, _, _, skel) = load_body(&bytes);
        let rig = Rig::new(&skel, &default_roles(&skel));
        eprintln!("\n=== {f}");
        for clip in ["test_fist_curl", "grip_fist"] {
            let pose = clip_frames(&g, clip, &skel).pop().unwrap();
            for side in ["Left", "Right"] {
                for finger in common::humanoid::FINGERS {
                    let chain: Vec<usize> = std::iter::once(format!("{side}Hand"))
                        .chain((1..=4).map(|k| format!("{side}Hand{finger}{k}")))
                        .filter_map(|n| common::humanoid::find(&skel, &n))
                        .collect();
                    let helper = palm_dir(&skel, side, &chain).unwrap();
                    let f3 = *chain.last().unwrap();
                    let f2 = chain[chain.len() - 2];
                    let rest3 = jpos(&skel, f3);
                    let posed3 = [pose[f3][12], pose[f3][13], pose[f3][14]];
                    // The posed F3 relative to the posed F2, mapped back by F2's
                    // parent motion is complex; use the curl of F2→F3 relative
                    // to F1→F2 in the posed frame instead.
                    let p1 = [pose[chain[1]][12], pose[chain[1]][13], pose[chain[1]][14]];
                    let p2 = [pose[f2][12], pose[f2][13], pose[f2][14]];
                    let bend = sub(sub(posed3, p2), sub(p2, p1));
                    // Express in rest frame: compare helper mapped through the
                    // posed F1 rotation.
                    let m = &pose[chain[1]];
                    let inv = skel.inverse_bind(chain[1]).unwrap();
                    let sk = meshforge::math::mat4_mul(m, &inv);
                    let helper_posed = meshforge::math::mat4_transform_vector(&sk, helper);
                    let lib = rig
                        .fingers
                        .iter()
                        .position(|c| c.joints[0] as usize == chain[1])
                        .and_then(|i| rig.finger_palm[i]);
                    let lib_posed = lib.map(|l| meshforge::math::mat4_transform_vector(&sk, l));
                    let cosh = meshforge::math::dot(meshforge::math::normalize(bend), helper_posed);
                    let cosl = lib_posed
                        .map(|l| meshforge::math::dot(meshforge::math::normalize(bend), l));
                    let _ = rest3;
                    eprintln!("  {clip:<15} {side:<5} {finger:<6}: cos(curl, helper palm) {cosh:+.2}  cos(curl, library palm) {}", cosl.map_or("none".into(), |c| format!("{c:+.2}")));
                }
            }
        }
    }
}

/// Posed dumps for the council renders (`scripts/w5_render.py`): per hero ×
/// tier × test clip, the WHOLE fused primitive (skin + base layer; never the
/// skin alone) posed at the clip's last frame with hlab's weights (A) and
/// ours (B). Written to the git-ignored `bench-results/local/w5/dump/`.
#[test]
#[ignore]
fn w5_render_dump() {
    use std::io::Write;
    let r = root();
    // W5_DUMP_DIR: a sub-directory of the git-ignored bench-results/local/
    // (default w5/dump). W5_CORRECTIVES=1 applies hlab's corrective shapes
    // (tests/support/correctives.rs) to both columns before skinning.
    let sub_dir = std::env::var("W5_DUMP_DIR").unwrap_or_else(|_| "w5/dump".into());
    assert!(
        !sub_dir.contains(".."),
        "W5_DUMP_DIR must stay under bench-results/local/"
    );
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../bench-results/local")
        .join(sub_dir);
    // W5_CORRECTIVES=rebuilt: column A with hlab's shipped correctives,
    // column B with the shoulder and elbow correctives rebuilt from B's
    // weights by hlab's rule (DQS − LBS, tests/support/rebuild.rs).
    let rebuilt = std::env::var("W5_CORRECTIVES").is_ok_and(|v| v == "rebuilt");
    let with_corr = rebuilt || std::env::var("W5_CORRECTIVES").is_ok_and(|v| v == "1");
    // W5_COMPARE=blender: column A is Blender's automatic weights (local
    // dumps from bench-blender/run_auto_weights.sh) instead of hlab's.
    let vs_blender = std::env::var("W5_COMPARE").is_ok_and(|v| v == "blender");
    assert!(
        !(vs_blender && with_corr),
        "hlab's correctives are not Blender's: plain skinning only"
    );
    std::fs::create_dir_all(&out).unwrap();
    for hero in ["hero-man", "hero-woman"] {
        // W5_TIERS: comma list of tiers (default game,phone); `full` is the
        // hero tier (body_full.glb).
        let tiers: Vec<String> = std::env::var("W5_TIERS")
            .unwrap_or_else(|_| "game,phone".into())
            .split(',')
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        for tier in tiers.iter().map(String::as_str) {
            let file = if tier == "full" {
                r.join(hero).join("body_full.glb")
            } else {
                r.join(hero).join(tier).join("body.glb")
            };
            let Ok(bytes) = std::fs::read(file) else {
                eprintln!("w5_render_dump: {hero}/{tier}: no body file, skipped");
                continue;
            };
            let g = gltf_anim::Glb::parse(&bytes).unwrap();
            let (pos, tris, wa, skel) = load_body(&bytes);
            let wa = if vs_blender {
                let c = blender_weights::load(hero, tier, &pos, &skel)
                    .unwrap_or_else(|| panic!("{hero}/{tier}: no Blender weights dump"));
                assert_eq!(c.unmatched, 0, "{hero}/{tier}: Blender vertices unmatched");
                c.weights
            } else {
                wa
            };
            let idx: Vec<u32> = tris.iter().flatten().copied().collect();
            // W5_SHOULDER=hlab: our column with ShoulderStyle::Hlab.
            let hlab_shoulder = std::env::var("W5_SHOULDER").is_ok_and(|v| v == "hlab");
            let bopts = AutoWeightsOptions {
                shoulder_style: if hlab_shoulder {
                    meshforge::weights::ShoulderStyle::Hlab
                } else {
                    meshforge::weights::ShoulderStyle::Heat
                },
                ..Default::default()
            };
            // Diagnostic overrides (W7): shoulder smoothing, loose cloth,
            // sleeve hand cap.
            let mut bopts = bopts;
            let envf = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<f32>().ok());
            if let Some(x) = envf("W7_SSMOOTH") {
                bopts.shoulder_smoothing = x as u32;
            }
            if let Some(x) = envf("W7_LOOSE") {
                bopts.transfer.loose_blend = x;
            }
            if let Some(x) = envf("W6_CUFF") {
                bopts.sleeve_hand_cap = x;
            }
            // Grip loop: W8_FINGER="finger_tip_lag=0.15,finger_axial_widen=1".
            if let Ok(list) = std::env::var("W8_FINGER") {
                for kv in list.split(',').filter(|s| !s.is_empty()) {
                    let (k, v) = kv.split_once('=').expect("W8_FINGER: key=value");
                    let x: f32 = v.parse().expect("W8_FINGER: number");
                    match k {
                        "finger_tip_lag" => bopts.finger_tip_lag = x,
                        "finger_root_smoothing" => bopts.finger_root_smoothing = x as u32,
                        "finger_root_cos" => bopts.finger_root_cos = x,
                        "finger_palm_widen" => bopts.finger_palm_widen = x,
                        "finger_axial_widen" => bopts.finger_axial_widen = x,
                        "finger_axial_widen_distal" => bopts.finger_axial_widen_distal = x,
                        "finger_palm_shift" => bopts.finger_palm_shift = x,
                        "finger_sparse_tip_lag" => bopts.finger_sparse_tip_lag = x,
                        "finger_sparse_base_shift" => bopts.finger_sparse_base_shift = x,
                        "finger_sparse_root_smoothing" => {
                            bopts.finger_sparse_root_smoothing = x as u32
                        }
                        "finger_thumb_base" => bopts.finger_thumb_base = x,
                        _ => panic!("W8_FINGER: unknown option {k}"),
                    }
                }
            }
            let wb = auto_weights_with(&TriMeshRef::new(&pos, &idx), &skel, &bopts)
                .unwrap()
                .weights;
            // Part per triangle: 0 = skin (largest welded shell), 1 = base layer.
            let wd = weld(&TriMeshRef::new(&pos, &idx), 1e-5);
            let sh = Shells::new(&wd.positions, &wd.tris);
            let skin_shell = sh.largest().unwrap() as u32;
            let mut part = vec![1u8; tris.len()];
            for (t, &src) in wd.tri_src.iter().enumerate() {
                if sh.tri_shell[t] == skin_shell {
                    part[src as usize] = 0;
                }
            }
            assert!(
                part.contains(&1),
                "{hero}/{tier}: no base layer; refusing to dump a body without it"
            );
            let jp = |pose: &[Mat4], n: &str| {
                let j = common::humanoid::find(&skel, n).unwrap();
                [pose[j][12], pose[j][13], pose[j][14]]
            };
            let corr = if with_corr {
                correctives::Correctives::load(&g, &pos)
            } else {
                None
            };
            assert!(
                !with_corr || corr.is_some(),
                "{hero}/{tier}: W5_CORRECTIVES set but no correctives"
            );
            let all: Vec<usize> = (0..pos.len()).collect();
            let corr_b = match &corr {
                Some(c) if rebuilt => Some(rebuild::rebuild(c, &skel, &pos, &wb, &all).corr),
                _ => corr.clone(),
            };
            for clip in [
                "test_arms_overhead",
                "test_fist_curl",
                "grip_fist",
                "test_forearm_twist",
            ] {
                // W5_CLIPS=grip_fist,...: only these clips.
                if std::env::var("W5_CLIPS").is_ok_and(|l| !l.split(',').any(|c| c == clip)) {
                    continue;
                }
                let Some(pose) = clip_frames(&g, clip, &skel).pop() else {
                    continue;
                };
                let src = match &corr {
                    Some(c) => c.morphed_at(&g, clip, 8, &skel, &pose, &pos),
                    None => pos.clone(),
                };
                let src_b = match &corr_b {
                    Some(c) => c.morphed_at(&g, clip, 8, &skel, &pose, &pos),
                    None => pos.clone(),
                };
                let (region, center, views, half): (&str, Point3, Vec<[f32; 3]>, f32) = match clip {
                    "test_arms_overhead" => (
                        "left shoulder",
                        jp(&pose, "LeftArm"),
                        vec![[0.0, 0.0, -1.0], [-1.0, 0.0, 0.0]],
                        0.17,
                    ),
                    "test_forearm_twist" => {
                        let (a, b) = (jp(&pose, "LeftForeArm"), jp(&pose, "LeftHand"));
                        (
                            "left forearm",
                            [
                                0.5 * (a[0] + b[0]),
                                0.5 * (a[1] + b[1]),
                                0.5 * (a[2] + b[2]),
                            ],
                            vec![[0.0, 0.0, -1.0], [0.0, -1.0, 0.0]],
                            0.15,
                        )
                    }
                    _ => {
                        let (h, i1, p1) = (
                            jp(&pose, "LeftHand"),
                            jp(&pose, "LeftHandIndex1"),
                            jp(&pose, "LeftHandPinky1"),
                        );
                        let n = meshforge::math::normalize(meshforge::math::cross(
                            sub(i1, h),
                            sub(p1, h),
                        ));
                        let across = meshforge::math::normalize(sub(i1, p1));
                        (
                            "left fist",
                            jp(&pose, "LeftHandMiddle1"),
                            vec![n, [-n[0], -n[1], -n[2]], across],
                            0.065,
                        )
                    }
                };
                let qa = skin_lbs(&src, &wa, &skel, &pose);
                let qb = skin_lbs(&src_b, &wb, &skel, &pose);
                let meta = serde_json::json!({
                    "correctives": if rebuilt { "A shipped, B rebuilt from B" } else if with_corr { "shipped" } else { "none" },
                    "b_shoulder_style": if hlab_shoulder { "hlab" } else { "heat" },
                    "hero": hero, "tier": tier, "clip": clip, "region": region,
                    "center": center, "views": views, "half": half,
                    "vertices": pos.len(), "triangles": tris.len(), "columns": ["A", "B"],
                    "labels": {"A": if vs_blender { "blender (C)" } else { "hlab (A)" }, "B": "meshforge (B)"},
                    "parts": "0 = skin, 1 = base layer (fused); always rendered together"
                });
                let mj = serde_json::to_vec(&meta).unwrap();
                let path = out.join(format!("{hero}_{tier}_{clip}.bin"));
                let mut f = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
                f.write_all(&(mj.len() as u32).to_le_bytes()).unwrap();
                f.write_all(&mj).unwrap();
                for q in [&qa, &qb] {
                    for p in q.iter() {
                        for c in p {
                            f.write_all(&c.to_le_bytes()).unwrap();
                        }
                    }
                }
                for t in &tris {
                    for v in t {
                        f.write_all(&v.to_le_bytes()).unwrap();
                    }
                }
                f.write_all(&part).unwrap();
                // Diagnostics (W5_DUMP_CLS=1): dominant joint per vertex for
                // A and B, u16 each, beside the dump.
                if std::env::var("W5_DUMP_CLS").is_ok_and(|v| v == "1") {
                    let mut c = std::io::BufWriter::new(
                        std::fs::File::create(path.with_extension("cls")).unwrap(),
                    );
                    for w in [&wa, &wb] {
                        for (j, x) in w.iter() {
                            let k = (0..4).max_by(|&a, &b| x[a].total_cmp(&x[b])).unwrap();
                            c.write_all(&j[k].to_le_bytes()).unwrap();
                        }
                    }
                }
                eprintln!("dumped {}", path.display());
            }
        }
    }
}

/// Where the arms-overhead volume change comes from: per-triangle signed
/// volume change (origin at the posed/rest centroid of the skin), bucketed
/// by the triangle's first vertex's dominant joint in B.
#[test]
#[ignore]
fn w5_volume_why() {
    let r = root();
    for f in ["hero-man/game/body.glb", "hero-woman/game/body.glb"] {
        let Ok(bytes) = std::fs::read(r.join(f)) else {
            continue;
        };
        let g = gltf_anim::Glb::parse(&bytes).unwrap();
        let (pos, tris, wa, skel) = load_body(&bytes);
        let idx: Vec<u32> = tris.iter().flatten().copied().collect();
        let wb = auto_weights_with(
            &TriMeshRef::new(&pos, &idx),
            &skel,
            &AutoWeightsOptions::default(),
        )
        .unwrap()
        .weights;
        let wd = weld(&TriMeshRef::new(&pos, &idx), 1e-5);
        let sh = Shells::new(&wd.positions, &wd.tris);
        let s = sh.largest().unwrap();
        let skin: Vec<[u32; 3]> = sh
            .shell_tris(s)
            .iter()
            .map(|&t| tris[wd.tri_src[t as usize] as usize])
            .collect();
        let pose = clip_frames(&g, "test_arms_overhead", &skel).pop().unwrap();
        let jn = |j: u16| {
            skel.bones[j as usize]
                .name
                .trim_start_matches("mixamorig:")
                .to_string()
        };
        let tv = |p: &[Point3], t: &[u32; 3]| -> f64 {
            let [a, b, c] = t.map(|i| p[i as usize].map(|x| x as f64));
            (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                + a[2] * (b[0] * c[1] - b[1] * c[0]))
                / 6.0
        };
        let v0: f64 = skin.iter().map(|t| tv(&pos, t)).sum();
        eprintln!("\n=== {f}: rest skin volume {:.4} m3", v0);
        let mut buckets: BTreeMap<String, (f64, f64)> = BTreeMap::new();
        let qa = skin_lbs(&pos, &wa, &skel, &pose);
        let qb = skin_lbs(&pos, &wb, &skel, &pose);
        let side = |p: Point3| if p[0] > 0.0 { "L" } else { "R" };
        for t in &skin {
            // Bucket by B's dominant joint, symmetric names merged.
            let d = jn(wb[t[0] as usize].0[0])
                .replace("Left", "")
                .replace("Right", "");
            let key = d;
            let e = buckets.entry(key).or_default();
            e.0 += tv(&qa, t) - tv(&pos, t);
            e.1 += tv(&qb, t) - tv(&pos, t);
            let _ = side;
        }
        let mut v: Vec<_> = buckets.into_iter().collect();
        v.sort_by(|a, b| (b.1 .1 - b.1 .0).abs().total_cmp(&(a.1 .1 - a.1 .0).abs()));
        eprintln!("  bucket (B dominant joint): dV% A, dV% B");
        for (k, (a, b)) in v.iter().take(14) {
            eprintln!("   {k:<16} {:+.3} {:+.3}", 100.0 * a / v0, 100.0 * b / v0);
        }
        let ta: f64 = v.iter().map(|x| x.1 .0).sum();
        let tb: f64 = v.iter().map(|x| x.1 .1).sum();
        eprintln!(
            "   total            {:+.3} {:+.3}",
            100.0 * ta / v0,
            100.0 * tb / v0
        );
        // Weight on the arm chain of torso-side vertices.
        let arm = |w: &Influences4| -> f32 {
            (0..4)
                .filter(|&k| {
                    let n = jn(w.0[k]);
                    n.contains("Arm") && !n.contains("Fore")
                })
                .map(|k| w.1[k])
                .sum()
        };
        let ls = common::humanoid::find(&skel, "LeftArm").unwrap();
        let ax = jpos(&skel, ls)[0];
        let mut cnt = (0, 0);
        for (i, p) in pos.iter().enumerate() {
            if p[0].abs() < 0.8 * ax && p[1] < jpos(&skel, ls)[1] {
                if arm(&wa[i]) > 0.05 {
                    cnt.0 += 1;
                }
                if arm(&wb[i]) > 0.05 {
                    cnt.1 += 1;
                }
            }
        }
        eprintln!("  torso vertices (|x| < 0.8 shoulder x, below the shoulder) with >5% upper-arm weight: A {} B {}", cnt.0, cnt.1);
    }
}

#[path = "support/xfer.rs"]
mod xfer;

/// Which sweatshirt vertices poke into the skin with arms overhead, after
/// transfer from hlab's skin weights (C) and from ours (B), against hlab's
/// own garment weights (A).
#[test]
#[ignore]
fn w5_poke_why() {
    use meshforge::weights::{
        transfer_weights_prepared, SkinnedMeshRef, TransferOptions, TransferSource,
    };
    let r = root();
    let clip = std::env::var("W5_CLIP").unwrap_or_else(|_| "test_arms_overhead".into());
    for (body_f, gar_f) in [
        (
            "hero-woman/game/body.glb",
            "hero-woman/game/garment_mh_sweatshirt-crew-crowd.glb",
        ),
        (
            "hero-woman/phone/body.glb",
            "hero-woman/phone/garment_mh_sweatshirt-crew-crowd.glb",
        ),
    ] {
        let Ok(bytes) = std::fs::read(r.join(body_f)) else {
            continue;
        };
        let gb = std::fs::read(r.join(gar_f)).unwrap();
        let g = gltf_anim::Glb::parse(&bytes).unwrap();
        let (pos, tris, wa, skel) = load_body(&bytes);
        let (gp, gt, gwa, gskel) = load_body(&gb);
        // Garment joint index -> body joint index.
        let jmap: Vec<u16> = gskel
            .bones
            .iter()
            .map(|b| skel.find(&b.name).unwrap_or(0))
            .collect();
        let gwa: Vec<Influences4> = gwa
            .iter()
            .map(|(j, w)| (j.map(|x| jmap[x as usize]), *w))
            .collect();
        let idx: Vec<u32> = tris.iter().flatten().copied().collect();
        let wb = auto_weights_with(
            &TriMeshRef::new(&pos, &idx),
            &skel,
            &AutoWeightsOptions::default(),
        )
        .unwrap()
        .weights;
        let wd = weld(&TriMeshRef::new(&pos, &idx), 1e-5);
        let sh = Shells::new(&wd.positions, &wd.tris);
        let s = sh.largest().unwrap();
        let skin_t: Vec<u32> = sh
            .shell_tris(s)
            .iter()
            .flat_map(|&t| tris[wd.tri_src[t as usize] as usize])
            .collect();
        let src_a = SkinnedMeshRef {
            mesh: TriMeshRef::new(&pos, &skin_t),
            weights: &wa,
        };
        let src_b = SkinnedMeshRef {
            mesh: TriMeshRef::new(&pos, &skin_t),
            weights: &wb,
        };
        let gidx: Vec<u32> = gt.iter().flatten().copied().collect();
        let dst = TriMeshRef::new(&gp, &gidx);
        let wc = transfer_weights_prepared(
            &TransferSource::new(&src_a).unwrap(),
            &dst,
            &TransferOptions::default(),
        )
        .unwrap()
        .0
        .weights;
        let wgb = transfer_weights_prepared(
            &TransferSource::new(&src_b).unwrap(),
            &dst,
            &TransferOptions::default(),
        )
        .unwrap()
        .0
        .weights;
        let pose = clip_frames(&g, &clip, &skel).pop().unwrap();
        let rest_bvh = Bvh::from_indices(&pos, &skin_t);
        let jn = |j: u16| {
            skel.bones[j as usize]
                .name
                .trim_start_matches("mixamorig:")
                .to_string()
        };
        let row = |w: &Influences4| {
            (0..4)
                .filter(|&k| w.1[k] > 0.01)
                .map(|k| format!("{}:{:.2}", jn(w.0[k]), w.1[k]))
                .collect::<Vec<_>>()
                .join(" ")
        };
        eprintln!("\n=== {gar_f} clip {clip}");
        for (col, sw, gw) in [("A", &wa, &gwa), ("C", &wa, &wc), ("B", &wb, &wgb)] {
            let ps = skin_lbs(&pos, sw, &skel, &pose);
            let pg = skin_lbs(&gp, gw, &skel, &pose);
            let bvh = Bvh::from_indices(&ps, &skin_t);
            let mut hits = Vec::new();
            for v in 0..gp.len() {
                if xfer::inside_by_rays(&rest_bvh, gp[v]) || !xfer::inside_by_rays(&bvh, pg[v]) {
                    continue;
                }
                let depth = bvh
                    .closest_point(pg[v], f32::INFINITY)
                    .map_or(0.0, |h| h.dist2.sqrt());
                hits.push((depth, v));
            }
            hits.sort_by(|a, b| b.0.total_cmp(&a.0));
            eprintln!(" {col}: {} poked", hits.len());
            for &(d, v) in hits.iter().take(6) {
                let h = rest_bvh.closest_point(gp[v], f32::INFINITY).unwrap();
                let t = &skin_t[3 * h.tri as usize..3 * h.tri as usize + 3];
                let near = t
                    .iter()
                    .zip(h.bary)
                    .max_by(|a, b| a.1.total_cmp(&b.1))
                    .unwrap()
                    .0;
                eprintln!(
                    "   v{v} depth {:.1}mm rest gap {:.1}mm pos ({:.3},{:.3},{:.3}) | A[{}] C[{}] B[{}] | skin A[{}] B[{}]",
                    1e3 * d, 1e3 * h.dist2.sqrt(), gp[v][0], gp[v][1], gp[v][2],
                    row(&gwa[v]), row(&wc[v]), row(&wgb[v]), row(&wa[*near as usize]), row(&wb[*near as usize])
                );
            }
        }
    }
}

/// Dominant-joint islands (< 3 vertices) of A and B, by joint.
#[test]
#[ignore]
fn w5_islands_why() {
    let r = root();
    for f in [
        "hero-man/phone/body.glb",
        "hero-man/game/body.glb",
        "hero-woman/phone/body.glb",
    ] {
        let Ok(bytes) = std::fs::read(r.join(f)) else {
            continue;
        };
        let (pos, tris, wa, skel) = load_body(&bytes);
        let idx: Vec<u32> = tris.iter().flatten().copied().collect();
        let wb = auto_weights_with(
            &TriMeshRef::new(&pos, &idx),
            &skel,
            &AutoWeightsOptions::default(),
        )
        .unwrap()
        .weights;
        let jn = |j: u16| {
            skel.bones[j as usize]
                .name
                .trim_start_matches("mixamorig:")
                .to_string()
        };
        eprintln!("\n=== {f}");
        for (col, w) in [("A", &wa), ("B", &wb)] {
            let dom = meshforge::weights::metrics::dominant(w);
            let n = pos.len();
            let mut parent: Vec<usize> = (0..n).collect();
            fn find(p: &mut [usize], mut x: usize) -> usize {
                while p[x] != x {
                    p[x] = p[p[x]];
                    x = p[x];
                }
                x
            }
            let mut used = vec![false; n];
            let mut nb: Vec<Vec<usize>> = vec![Vec::new(); n];
            for t in &tris {
                for k in 0..3 {
                    let (a, b) = (t[k] as usize, t[(k + 1) % 3] as usize);
                    used[a] = true;
                    nb[a].push(b);
                    if dom[a] == dom[b] {
                        let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
                        parent[ra.max(rb)] = ra.min(rb);
                    }
                }
            }
            let mut size = vec![0; n];
            for v in 0..n {
                if used[v] {
                    let r = find(&mut parent, v);
                    size[r] += 1;
                }
            }
            let mut out: BTreeMap<String, usize> = BTreeMap::new();
            for v in 0..n {
                if used[v] && find(&mut parent, v) == v && size[v] < 3 {
                    let around: BTreeMap<String, usize> =
                        nb[v].iter().fold(BTreeMap::new(), |mut m, &o| {
                            *m.entry(jn(dom[o])).or_default() += 1;
                            m
                        });
                    let sur = around
                        .iter()
                        .max_by_key(|x| x.1)
                        .map(|x| x.0.clone())
                        .unwrap_or_default();
                    *out.entry(format!("{} in {}", jn(dom[v]), sur)).or_default() += 1;
                }
            }
            eprintln!(" {col}: {} islands: {out:?}", out.values().sum::<usize>());
        }
    }
}
