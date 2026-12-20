//! Animation rows (README "Animation"): the `anim_glb` input, a skinned,
//! morphing, animated tube creature written by meshforge's exporter
//! (`--write-inputs`), its import and export, and the shape-key blend.
//!
//! * `anim_import`: read the file and import it (mesh, skin, morph targets,
//!   animation), timed. Dumped: the mesh posed at `pose_time` (every action
//!   sampled there), for the sampled-pose comparison with Blender.
//! * `anim_export`: the file imported once, untimed; export a GLB with the
//!   skin, morph targets and animation, and write it, timed. Dumped: the
//!   GLB, judged by bench-quality against the input file (posed and morphed
//!   positions at several times, read back by meshforge's importer).
//! * `shape_key_blend`: `keys` shape keys on the input mesh (offsets from
//!   [`key_offset`], untimed); timed: set every value ([`key_value`]) and
//!   evaluate the blended positions.

use crate::{f, timed, u, Input, Runner};
use meshforge::anim::{Action, Channel, Curve, Interpolation, Path, Target};
use meshforge::io::gltf;
use meshforge::shape_keys::{self, ShapeKey};
use meshforge::skin::{Influence, Skeleton, SkinWeights};
use meshforge::{Mesh, Scene};
use serde_json::{json, Value};

/// The ops of this module.
pub const OPS: &[&str] = &["anim_import", "anim_export", "shape_key_blend"];

/// The creature's tube: `around` vertices per ring, `rings` + 1 rings
/// along +Y from 0 to `length`, radius `radius`; open ends, quads facing
/// out. Vertex `r * around + a` is at angle `2 pi a / around` on ring `r`.
pub fn gen_tube(around: u32, rings: u32, length: f64, radius: f64) -> Input {
    use std::f64::consts::PI;
    let mut g = Input::new();
    for r in 0..=rings {
        let y = length * r as f64 / rings as f64;
        for a in 0..around {
            let t = 2.0 * PI * a as f64 / around as f64;
            g.p(radius * t.cos(), y, radius * t.sin());
        }
    }
    let v = |r: u32, a: u32| r * around + a % around;
    for r in 0..rings {
        for a in 0..around {
            g.face(&[v(r, a), v(r + 1, a), v(r + 1, a + 1), v(r, a + 1)]);
        }
    }
    g
}

/// The `anim_glb` scene: the tube on a chain of `joints` joints along it
/// (linear weights between the two nearest), `targets` morph targets (a
/// radial bulge each, centred along the tube) and one action `swim` of
/// `duration` s with a key every `1 / key_rate` s: each joint turns about
/// Z on a travelling sine wave, each target's weight on a sine.
pub fn anim_scene(p: &Value) -> Result<Scene, String> {
    let around = u(p, "around")?;
    let rings = u(p, "rings")?;
    let length = f(p, "length", 4.0);
    let radius = f(p, "radius", 0.25);
    let nj = u(p, "joints")? as usize;
    let nt = u(p, "targets")? as usize;
    let duration = f(p, "duration", 2.0) as f32;
    let key_rate = f(p, "key_rate", 8.0) as f32;
    if nj < 2 || nt == 0 {
        return Err("anim_glb: joints >= 2 and targets >= 1".into());
    }
    let mut mesh = gen_tube(around, rings, length, radius).mesh()?;
    let seg = length as f32 / (nj - 1) as f32;
    let mut sk = Skeleton::new();
    for j in 0..nj {
        let bind = meshforge::math::mat4_from_trs(
            [0.0, j as f32 * seg, 0.0],
            [0.0, 0.0, 0.0, 1.0],
            [1.0; 3],
        );
        let parent = (j > 0).then(|| (j - 1) as u16);
        sk.add_bone(&format!("j{j:02}"), parent, bind)
            .map_err(|e| format!("{e:?}"))?;
    }
    let mut w = SkinWeights::new(mesh.vertex_slots());
    let verts: Vec<_> = mesh.vertices().collect();
    for &v in &verts {
        let y = mesh.position(v)[1] / seg;
        let j0 = (y.floor() as usize).min(nj - 2);
        let t = (y - j0 as f32).clamp(0.0, 1.0);
        w.set(
            v.index(),
            &[
                Influence {
                    bone: j0 as u16,
                    weight: 1.0 - t,
                },
                Influence {
                    bone: (j0 + 1) as u16,
                    weight: t,
                },
            ],
        )
        .map_err(|e| format!("{e:?}"))?;
    }
    mesh.set_skin_weights(w).map_err(|e| format!("{e:?}"))?;
    let mut keys = Vec::with_capacity(nt);
    for k in 0..nt {
        let yc = (k as f32 + 0.5) * length as f32 / nt as f32;
        let mut off = vec![[0.0f32; 3]; mesh.vertex_slots()];
        for &v in &verts {
            let p = mesh.position(v);
            let s = 0.08 * (-((p[1] - yc) / 0.3).powi(2)).exp() / radius as f32;
            off[v.index()] = [p[0] * s, 0.0, p[2] * s];
        }
        let name = format!("bulge{k:02}");
        shape_keys::set_offsets(&mut mesh, &name, off);
        keys.push(ShapeKey::new(&name));
    }
    let mut scene = Scene::new();
    let si = scene.add_skeleton(sk);
    let oi = scene.add_object("creature", mesh, Some(si));
    scene.objects[oi].shape_keys = keys;
    let n_keys = (duration * key_rate).round() as usize + 1;
    let times: Vec<f32> = (0..n_keys).map(|i| i as f32 / key_rate).collect();
    let tau = std::f32::consts::TAU;
    let mut channels = Vec::new();
    for j in 0..nj {
        let mut c = Curve::new(Interpolation::Linear, 4);
        for &t in &times {
            let a = 0.25 * (tau * t / duration * 2.0 - j as f32 * 0.4).sin();
            c.times.push(t);
            c.values
                .extend_from_slice(&[0.0, 0.0, (a / 2.0).sin(), (a / 2.0).cos()]);
        }
        channels.push(Channel {
            target: Target::Joint {
                skeleton: si,
                joint: j,
            },
            path: Path::Rotation,
            curve: c,
        });
    }
    for k in 0..nt {
        let mut c = Curve::new(Interpolation::Linear, 1);
        for &t in &times {
            c.times.push(t);
            c.values
                .push(0.5 + 0.5 * (tau * t / duration + k as f32).sin());
        }
        channels.push(Channel {
            target: Target::ShapeKey { object: oi, key: k },
            path: Path::Weight,
            curve: c,
        });
    }
    scene.actions.push(Action {
        name: "swim".into(),
        channels,
    });
    Ok(scene)
}

/// The `anim_glb` input file (`--write-inputs`).
pub fn anim_glb(p: &Value) -> Result<Vec<u8>, String> {
    let scene = anim_scene(p)?;
    gltf::export_glb_with(&scene, &gltf::ExportOptions::default()).map_err(|e| e.to_string())
}

/// Key `k`'s offset at `p` (both sides compute it the same way, in f64,
/// stored as f32).
pub fn key_offset(k: usize, p: [f32; 3]) -> [f32; 3] {
    let (x, y, z) = (p[0] as f64, p[1] as f64, p[2] as f64);
    let a = 0.01 * ((k % 5) + 1) as f64;
    let b = 0.005 * (k % 7) as f64;
    let c = [(k & 1) as f64, ((k >> 1) & 1) as f64, ((k >> 2) & 1) as f64];
    [
        (a * c[0] * x + b * y * z) as f32,
        (a * c[1] * y + b * x * z) as f32,
        (a * c[2] * z + b * x * y) as f32,
    ]
}

/// Key `k`'s value in the timed blend.
pub fn key_value(k: usize) -> f32 {
    ((k * 7) % 11) as f32 / 10.0
}

/// The input file of an anim case (`$MESHFORGE_BENCH_INPUTS/<case>.glb`).
fn input_file(case: &Value) -> Result<std::path::PathBuf, String> {
    crate::roundtrip_input(case)
}

pub fn prepare(op: &str, case: &Value, p: &Value) -> Option<Result<(String, Runner), String>> {
    match op {
        "anim_import" => Some(prepare_import(case)),
        "anim_export" => Some(prepare_export(case)),
        "shape_key_blend" => Some(prepare_blend(p)),
        _ => None,
    }
}

fn prepare_import(case: &Value) -> Result<(String, Runner), String> {
    let path = input_file(case)?;
    let sha = meshforge_bench::sha256::hex(&std::fs::read(&path).map_err(|e| e.to_string())?);
    Ok((
        "std::fs::read + io::gltf::import_full (mesh, skin, morph targets, animations)".into(),
        Box::new(move |_| {
            let (t, r) = timed(|| -> Result<_, String> {
                let b = std::fs::read(&path).map_err(|e| e.to_string())?;
                let (scene, _, _) = gltf::import_full(&b, &gltf::ImportOptions::default(), None)
                    .map_err(|e| e.to_string())?;
                Ok(scene)
            });
            let mut scene = r?;
            if scene.objects.len() != 1 {
                return Err(format!("expected 1 object, got {}", scene.objects.len()));
            }
            let channels: usize = scene.actions.iter().map(|a| a.channels.len()).sum();
            let o = scene.objects.swap_remove(0);
            Ok((
                t,
                o.mesh,
                json!({ "input_sha256": sha, "shape_keys": o.shape_keys.len(),
                        "actions": scene.actions.len(), "channels": channels }),
            ))
        }),
    ))
}

fn prepare_export(case: &Value) -> Result<(String, Runner), String> {
    let path = input_file(case)?;
    let b = std::fs::read(&path).map_err(|e| e.to_string())?;
    let sha = meshforge_bench::sha256::hex(&b);
    let (scene, _, _) =
        gltf::import_full(&b, &gltf::ImportOptions::default(), None).map_err(|e| e.to_string())?;
    let out = crate::roundtrip_output();
    Ok((
        "io::gltf::export_glb_with (skin, morph targets with normals, animations) + std::fs::write; the file imported once, untimed".into(),
        Box::new(move |_| {
            let (t, r) = timed(|| -> Result<_, String> {
                let glb = gltf::export_glb_with(&scene, &gltf::ExportOptions::default())
                    .map_err(|e| e.to_string())?;
                std::fs::write(&out, &glb).map_err(|e| e.to_string())?;
                Ok(glb.len())
            });
            let len = r?;
            Ok((
                t,
                scene.objects[0].mesh.clone(),
                json!({ "input_sha256": sha, "glb_bytes": len }),
            ))
        }),
    ))
}

fn prepare_blend(p: &Value) -> Result<(String, Runner), String> {
    let n = u(p, "keys")? as usize;
    Ok((
        "shape_keys::blend_into (values set, every key summed in blocks, rayon) into a positions buffer".into(),
        Box::new(move |mut m: Mesh| {
            // Untimed: the keys.
            let mut keys = Vec::with_capacity(n);
            let verts: Vec<_> = m.vertices().collect();
            for k in 0..n {
                let mut off = vec![[0.0f32; 3]; m.vertex_slots()];
                for &v in &verts {
                    off[v.index()] = key_offset(k, m.position(v));
                }
                let name = format!("k{k:02}");
                shape_keys::set_offsets(&mut m, &name, off);
                keys.push(ShapeKey::new(&name));
            }
            let mut out = vec![[0.0f32; 3]; m.vertex_slots()];
            let (t, ()) = timed(|| {
                for (k, key) in keys.iter_mut().enumerate() {
                    key.value = key_value(k);
                }
                // The basis, then every key added (as `shape_keys::blend`).
                out.copy_from_slice(m.positions());
                shape_keys::blend_into(&m, &keys, &mut out);
            });
            for k in 0..n {
                shape_keys::remove_offsets(&mut m, &format!("k{k:02}"));
            }
            m.positions_mut().copy_from_slice(&out);
            Ok((t, m, json!({ "keys": n })))
        }),
    ))
}

/// bench-quality's dump of an anim case (after the generic one): the posed
/// mesh (`anim_import`) or the written GLB and input (`anim_export`).
pub fn dump(dir: &std::path::Path, case: &Value) -> Result<(), String> {
    use meshforge_bench::meshfile::MeshFile;
    let name = case["name"].as_str().unwrap_or("?");
    let io = |e: std::io::Error| e.to_string();
    match case["op"].as_str() {
        Some("anim_import") => {
            let b = std::fs::read(input_file(case)?).map_err(io)?;
            let t = case["op_params"]["pose_time"].as_f64().unwrap_or(1.0) as f32;
            let m = meshforge_bench::anim_quality::posed_at(&b, t)?;
            MeshFile::from_mesh(&m, None, None)
                .write(&dir.join(format!("{name}.mfbq")))
                .map_err(io)?;
        }
        Some("anim_export") => {
            std::fs::copy(input_file(case)?, dir.join(format!("{name}.input.glb"))).map_err(io)?;
            std::fs::copy(crate::roundtrip_output(), dir.join(format!("{name}.glb"))).map_err(io)?;
        }
        _ => {}
    }
    Ok(())
}
