//! `meshforge weights` (auto_weights) and `meshforge transfer` (transfer_weights).
//! Skinning is not part of the JSON command API yet, so these call
//! `meshforge::weights` directly on an imported `Scene`.

use crate::error::{write_file, CliError, CliResult};
use crate::load;
use crate::run::check_glb_path;
use crate::Out;
use meshforge::io::gltf;
use meshforge::weights::{
    auto_weights_with, transfer_weights_prepared, AutoWeightsOptions, Influences4, ShoulderStyle,
    SkinnedMeshRef, TransferOptions, TransferSource, TriMeshRef, WeightsReport,
};
use meshforge::{Point3, Scene, Skeleton, SkinWeights};
use serde_json::{json, Value};
use std::time::Instant;

fn lower_debug<T: std::fmt::Debug>(t: T) -> String {
    let s = format!("{t:?}");
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

fn report_json(r: &WeightsReport) -> Value {
    json!({
        "shells": r.shells.iter().map(|s| json!({
            "role": lower_debug(s.role), "method": lower_debug(s.method),
            "vertices": s.vertices, "triangles": s.triangles,
        })).collect::<Vec<_>>(),
        "unattached_vertices": r.unattached_vertices,
        "fallback_used": r.fallback_used,
        "negative_clamped": r.negative_clamped,
        "timings_ms": r.timings_ms.iter().map(|(k, v)| json!({"stage": k, "ms": (f64::from(*v) * 100.0).round() / 100.0})).collect::<Vec<_>>(),
        "total_ms": (f64::from(r.total_ms()) * 100.0).round() / 100.0,
        "warnings": r.warnings,
    })
}

/// Vertices whose largest weight is on each joint (a quick sanity check).
fn coverage(w: &[Influences4], skel: &Skeleton) -> Value {
    let mut n = vec![0usize; skel.len()];
    for (j, wt) in w {
        let k = (0..4).max_by(|&a, &b| wt[a].total_cmp(&wt[b])).unwrap_or(0);
        if let Some(c) = n.get_mut(j[k] as usize) {
            *c += 1;
        }
    }
    let mut m = serde_json::Map::new();
    for (b, c) in skel.bones.iter().zip(n) {
        m.insert(b.name.clone(), json!(c));
    }
    Value::Object(m)
}

fn report_text(r: &Value) -> String {
    let mut t = String::new();
    for s in r["shells"].as_array().into_iter().flatten() {
        t.push_str(&format!(
            "  shell: {} via {}, {} verts, {} tris\n",
            s["role"].as_str().unwrap_or(""),
            s["method"].as_str().unwrap_or(""),
            s["vertices"],
            s["triangles"]
        ));
    }
    t.push_str(&format!(
        "  unattached vertices: {}, fallback used: {}, total {} ms\n",
        r["unattached_vertices"], r["fallback_used"], r["total_ms"]
    ));
    for w in r["warnings"].as_array().into_iter().flatten() {
        t.push_str(&format!("  warning: {}\n", w.as_str().unwrap_or("")));
    }
    t
}

fn coverage_text(c: &Value) -> String {
    let parts: Vec<String> = c
        .as_object()
        .map(|m| m.iter().map(|(k, v)| format!("{k}={v}")).collect())
        .unwrap_or_default();
    format!("  dominant joint per vertex: {}\n", parts.join(", "))
}

/// Concatenated triangle soup of all objects, with per-object vertex offsets.
fn merged(scene: &Scene, idx: &[usize]) -> (Vec<Point3>, Vec<u32>, Vec<usize>) {
    let (mut pos, mut tri, mut offs) = (Vec::new(), Vec::new(), Vec::new());
    for &i in idx {
        let m = &scene.objects[i].mesh;
        let off = pos.len() as u32;
        offs.push(pos.len());
        pos.extend_from_slice(m.positions());
        for t in m.to_triangles() {
            tri.extend(t.iter().map(|&v| v + off));
        }
    }
    offs.push(pos.len());
    (pos, tri, offs)
}

fn to_skin(w: &[Influences4]) -> SkinWeights {
    let (j, wt): (Vec<[u16; 4]>, Vec<[f32; 4]>) = w.iter().copied().unzip();
    SkinWeights::from_fixed(&j, &wt).unwrap_or_default()
}

fn write_scene(path: &str, scene: &Scene) -> CliResult<usize> {
    let glb = gltf::export_glb(scene)
        .map_err(|e| CliError::command("export", format!("cannot encode glb: {e}")))?;
    write_file(path, &glb)?;
    Ok(glb.len())
}

pub fn weights(
    body: &str,
    skeleton_from: Option<&str>,
    skin: usize,
    shoulder_style: &str,
    out: Option<&str>,
) -> CliResult<Out> {
    let shoulder_style = match shoulder_style {
        "correctives" | "hlab" => ShoulderStyle::Correctives,
        _ => ShoulderStyle::Heat,
    };
    if let Some(o) = out {
        check_glb_path(o)?;
    }
    let bf = load::read_model(body)?;
    let (scene, _) = load::load_scene(&bf)?;
    if scene.objects.is_empty() {
        return Err(
            CliError::command("empty", format!("'{body}' has no meshes"))
                .hint("pass the mesh to weight as the first argument"),
        );
    }
    let skel_path = skeleton_from.unwrap_or(body);
    let sscene = if skeleton_from.is_some() {
        load::load_scene(&load::read_model(skel_path)?)?.0
    } else {
        scene.clone()
    };
    let Some(skel) = sscene.skeletons.get(skin).cloned() else {
        let n = sscene.skeletons.len();
        return Err(if n == 0 {
            CliError::command("no_skeleton", format!("'{skel_path}' has no skeleton (no glTF skin)"))
                .hint("pass --skeleton-from rig.glb: a glTF with a skinned mesh bound to the armature (meshforge reads skeletons from glTF skins)")
        } else {
            CliError::usage(format!("--skin {skin}: '{skel_path}' has {n} skin(s)"))
                .hint(format!("use --skin 0..{}", n - 1))
        });
    };
    let idx: Vec<usize> = (0..scene.objects.len()).collect();
    let (pos, tri, offs) = merged(&scene, &idx);
    let t0 = Instant::now();
    let o = auto_weights_with(&TriMeshRef::new(&pos, &tri), &skel, &AutoWeightsOptions { shoulder_style, ..Default::default() }).map_err(|e| {
        CliError::command("weights_failed", format!("auto_weights failed: {e}"))
            .hint("run 'meshforge validate' on the body and the skeleton file; the skeleton needs at least one deforming joint inside the mesh")
    })?;
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    let mut outscene = Scene::new();
    let k = outscene.add_skeleton(skel.clone());
    for (n, ob) in scene.objects.iter().enumerate() {
        let mut mesh = ob.mesh.clone();
        let _ = mesh.set_skin_weights(to_skin(&o.weights[offs[n]..offs[n + 1]]));
        outscene.add_object(&ob.name, mesh, Some(k));
    }
    let rep = report_json(&o.report);
    let cov = coverage(&o.weights, &skel);
    let mut j = json!({
        "body": body, "skeleton_from": skel_path, "joints": skel.len(),
        "objects": scene.objects.iter().map(|o| o.name.clone()).collect::<Vec<_>>(),
        "vertices": pos.len(), "triangles": tri.len() / 3, "ms": (ms * 10.0).round() / 10.0,
        "report": rep, "dominant_joint_vertices": cov,
    });
    let mut t = format!(
        "auto_weights: {} vertices, {} triangles, {} joints ({ms:.0} ms)\n",
        pos.len(),
        tri.len() / 3,
        skel.len()
    );
    t.push_str(&report_text(&j["report"]));
    t.push_str(&coverage_text(&j["dominant_joint_vertices"]));
    if let Some(p) = out {
        let n = write_scene(p, &outscene)?;
        j["output"] = json!({"path": p, "bytes": n});
        t.push_str(&format!("wrote {p} ({n} bytes)\n"));
    } else {
        t.push_str("(no --out given: nothing written)\n");
    }
    Ok(Out { json: j, text: t })
}

pub fn transfer(src: &str, dst: &str, out: Option<&str>, exclude: &[String]) -> CliResult<Out> {
    if let Some(o) = out {
        check_glb_path(o)?;
    }
    let (sscene, _) = load::load_scene(&load::read_model(src)?)?;
    let first = sscene
        .objects
        .iter()
        .find(|o| o.skeleton.is_some() && o.mesh.skin_weights().is_some());
    let Some(k) = first.and_then(|o| o.skeleton) else {
        return Err(CliError::command("not_skinned", format!("'{src}' has no skinned mesh"))
            .hint(format!("the source must be skinned; make one with 'meshforge weights {src} --skeleton-from rig.glb --out skinned.glb'")));
    };
    let skel = sscene.skeletons[k].clone();
    let idx: Vec<usize> = (0..sscene.objects.len())
        .filter(|&i| {
            sscene.objects[i].skeleton == Some(k) && sscene.objects[i].mesh.skin_weights().is_some()
        })
        .collect();
    let (pos, tri, _) = merged(&sscene, &idx);
    let mut sw: Vec<Influences4> = Vec::with_capacity(pos.len());
    for &i in &idx {
        let m = &sscene.objects[i].mesh;
        let (j, w) = m.skin_weights().expect("filtered").to_fixed4();
        sw.extend(j.into_iter().zip(w));
    }
    let mut opts = TransferOptions::default();
    let mut excluded = Vec::new();
    for p in exclude
        .iter()
        .flat_map(|e| e.split(','))
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        let hits: Vec<u16> = skel
            .bones
            .iter()
            .enumerate()
            .filter(|(_, b)| b.name.starts_with(p))
            .map(|(i, _)| i as u16)
            .collect();
        if hits.is_empty() {
            let names: Vec<&str> = skel.bones.iter().map(|b| b.name.as_str()).collect();
            return Err(
                CliError::usage(format!("--exclude-joints '{p}' matches no joint")).hint(format!(
                    "it is a name prefix; joints are: {}",
                    names.join(", ")
                )),
            );
        }
        for h in hits {
            excluded.push(skel.bones[h as usize].name.clone());
            opts.exclude_joints.push(h);
        }
    }
    let prep = TransferSource::new(&SkinnedMeshRef {
        mesh: TriMeshRef::new(&pos, &tri),
        weights: &sw,
    })
    .map_err(|e| {
        CliError::command("weights_failed", format!("bad source '{src}': {e}"))
            .hint(format!("run 'meshforge validate {src}'"))
    })?;
    let (dscene, _) = load::load_scene(&load::read_model(dst)?)?;
    let mut outscene = Scene::new();
    let sk = outscene.add_skeleton(skel.clone());
    let mut per = Vec::new();
    let mut t = format!(
        "transfer from '{src}' ({} verts, {} joints)\n",
        pos.len(),
        skel.len()
    );
    let t0 = Instant::now();
    for ob in &dscene.objects {
        let dpos = ob.mesh.positions();
        let dtri: Vec<u32> = ob.mesh.to_triangles().into_iter().flatten().collect();
        let (o, st) = transfer_weights_prepared(&prep, &TriMeshRef::new(dpos, &dtri), &opts)
            .map_err(|e| {
                CliError::command(
                    "weights_failed",
                    format!("transfer to '{}' failed: {e}", ob.name),
                )
                .hint(format!("run 'meshforge validate {dst}'"))
            })?;
        let matched: usize = st.shells.iter().map(|s| s.matched).sum();
        let inpainted: usize = st.shells.iter().map(|s| s.inpainted).sum();
        let rep = report_json(&o.report);
        t.push_str(&format!(
            "  '{}': {} verts, {matched} matched, {inpainted} inpainted\n",
            ob.name,
            dpos.len()
        ));
        t.push_str(&report_text(&rep));
        per.push(json!({"object": ob.name, "vertices": dpos.len(), "matched": matched, "inpainted": inpainted,
            "max_distance": st.max_distance, "report": rep, "dominant_joint_vertices": coverage(&o.weights, &skel)}));
        let mut mesh = ob.mesh.clone();
        let _ = mesh.set_skin_weights(to_skin(&o.weights));
        outscene.add_object(&ob.name, mesh, Some(sk));
    }
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    let mut j = json!({"source": src, "destination": dst, "joints": skel.len(), "excluded_joints": excluded,
        "ms": (ms * 10.0).round() / 10.0, "objects": per});
    if let Some(p) = out {
        let n = write_scene(p, &outscene)?;
        j["output"] = json!({"path": p, "bytes": n});
        t.push_str(&format!("wrote {p} ({n} bytes)\n"));
    } else {
        t.push_str("(no --out given: nothing written)\n");
    }
    Ok(Out { json: j, text: t })
}
