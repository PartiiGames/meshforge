//! `meshforge info` and `meshforge validate`.

use crate::error::{CliError, CliResult};
use crate::load;
use crate::Out;
use meshforge::attr::{AttrDomain, MATERIAL};
use meshforge::command::Session;
use meshforge::io::gltf::ImportStats;
use meshforge::{Mesh, Skeleton};
use serde_json::{json, Value};

struct Loaded {
    /// `glb`, `gltf`, `obj` or `mfs`.
    format: &'static str,
    bytes: usize,
    /// For a session file: its history and log length.
    session_info: Option<Value>,
    session: Session,
    names: Vec<String>,
    stats: Vec<ImportStats>,
    doc: Option<Value>,
}

fn load(path: &str) -> CliResult<Loaded> {
    if path.to_ascii_lowercase().ends_with(".mfs") {
        if !std::path::Path::new(path).exists() {
            return Err(CliError::io(format!("session '{path}' does not exist"))
                .hint("create it with 'meshforge apply --session FILE.mfs -e <command>'"));
        }
        let (sf, session) = crate::session_file::SessionFile::open(path)?;
        let names = session.objects().iter().map(|o| o.name.clone()).collect();
        let h = session.history();
        return Ok(Loaded {
            format: "mfs",
            bytes: std::fs::metadata(path).map_or(0, |m| m.len() as usize),
            session_info: Some(
                json!({"session_format": sf.version(), "logged_commands": sf.log.len(), "max_faces": sf.max_faces,
                "max_total_faces": sf.max_total_faces, "total_faces": session.total_faces(),
                "history": {"undo": h.undo, "redo": h.redo}}),
            ),
            session,
            names,
            stats: Vec::new(),
            doc: None,
        });
    }
    let file = load::read_model(path).map_err(|e| {
        if crate::session_file::looks_like_session(path) {
            e.hint("this looks like a meshforge session; name it .mfs, or inspect it with 'meshforge apply --session FILE.mfs -e '{\"op\":\"query\"}''")
        } else {
            e
        }
    })?;
    let mut session = Session::new();
    let res = load::load_into(&mut session, &file, &load::stem(path))?;
    let names = res["created_objects"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let (_, stats) = load::load_scene(&file)?;
    let doc = load::gltf_doc(&file);
    Ok(Loaded {
        format: file.format.name(),
        bytes: file.bytes.len(),
        session_info: None,
        session,
        names,
        stats,
        doc,
    })
}

fn query(session: &mut Session, mut cmd: Value) -> Value {
    // Full whatever the session's `default_reply` (a replayed .mfs may set
    // brief, which drops counts' edges and slots).
    cmd["reply"] = Value::String("full".into());
    let r: Value =
        serde_json::from_str(&session.apply_json(&cmd.to_string())).unwrap_or(Value::Null);
    r["result"]["query"].clone()
}

fn attr_layers(m: &Mesh) -> Value {
    let mut o = serde_json::Map::new();
    for (d, k) in [
        (AttrDomain::Vertex, "vertex"),
        (AttrDomain::Corner, "corner"),
        (AttrDomain::Face, "face"),
    ] {
        let names: Vec<&str> = m.attr_names(d).collect();
        if !names.is_empty() {
            o.insert(k.into(), json!(names));
        }
    }
    Value::Object(o)
}

fn materials_used(m: &Mesh) -> Vec<i32> {
    let mut v: Vec<i32> = m
        .attr(AttrDomain::Face, MATERIAL)
        .and_then(|a| a.as_i32())
        .map(|a| {
            m.faces()
                .filter_map(|f| a.get(f.index()).copied())
                .filter(|&x| x >= 0)
                .collect()
        })
        .unwrap_or_default();
    v.sort_unstable();
    v.dedup();
    v
}

fn boundary_edges(m: &Mesh) -> usize {
    m.edges().filter(|&e| m.is_boundary_edge(e)).count()
}

fn doc_len(doc: &Option<Value>, key: &str) -> usize {
    doc.as_ref()
        .and_then(|d| d.get(key))
        .and_then(Value::as_array)
        .map_or(0, Vec::len)
}

/// (meshes with morph targets, total targets) from the glTF JSON.
fn morph_targets(doc: &Option<Value>) -> (usize, usize) {
    let Some(meshes) = doc
        .as_ref()
        .and_then(|d| d.get("meshes"))
        .and_then(Value::as_array)
    else {
        return (0, 0);
    };
    let mut with = 0;
    let mut total = 0;
    for m in meshes {
        let n = m["primitives"]
            .as_array()
            .map(|p| {
                p.iter()
                    .map(|p| p["targets"].as_array().map_or(0, Vec::len))
                    .max()
                    .unwrap_or(0)
            })
            .unwrap_or(0);
        if n > 0 {
            with += 1;
            total += n;
        }
    }
    (with, total)
}

fn fmt3(v: &Value) -> String {
    v.as_array()
        .map(|a| {
            let s: Vec<String> = a
                .iter()
                .map(|x| format!("{:.4}", x.as_f64().unwrap_or(0.0)))
                .collect();
            format!("[{}]", s.join(", "))
        })
        .unwrap_or_else(|| "?".into())
}

/// Grows the box (`lo`, `hi`) by a `{"min","max"}` JSON box.
fn grow(b: &Value, lo: &mut [f64; 3], hi: &mut [f64; 3]) {
    if let (Some(mn), Some(mx)) = (b["min"].as_array(), b["max"].as_array()) {
        for k in 0..3 {
            lo[k] = lo[k].min(mn[k].as_f64().unwrap_or(0.0));
            hi[k] = hi[k].max(mx[k].as_f64().unwrap_or(0.0));
        }
    }
}

fn bbox_json(lo: [f64; 3], hi: [f64; 3]) -> Value {
    if lo[0].is_finite() {
        let size: Vec<f64> = (0..3).map(|k| hi[k] - lo[k]).collect();
        let center: Vec<f64> = (0..3).map(|k| (hi[k] + lo[k]) * 0.5).collect();
        json!({"min": lo, "max": hi, "center": center, "size": size})
    } else {
        Value::Null
    }
}

pub fn info(path: &str) -> CliResult<Out> {
    let mut l = load(path)?;
    let mut objects = Vec::new();
    let (mut tv, mut te, mut tf, mut tt) = (0u64, 0u64, 0u64, 0u64);
    // Totals with modifier stacks evaluated (what export writes).
    let (mut ev_faces, mut ev_tris) = (0u64, 0u64);
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    // The cages' box, reported when some object has modifiers.
    let (mut clo, mut chi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    let mut any_modifiers = false;
    let mut mats_all: Vec<i32> = Vec::new();
    for (i, name) in l.names.clone().iter().enumerate() {
        let q = query(
            &mut l.session,
            json!({"op":"query","object":name,"include":["counts","bbox"]}),
        );
        let o = l.session.object(name).expect("just imported");
        let c = &q["counts"];
        tv += c["vertices"].as_u64().unwrap_or(0);
        te += c["edges"].as_u64().unwrap_or(0);
        tf += c["faces"].as_u64().unwrap_or(0);
        tt += c["triangles"].as_u64().unwrap_or(0);
        grow(&q["bbox"], &mut lo, &mut hi);
        if q["cage_bbox"].is_null() {
            grow(&q["bbox"], &mut clo, &mut chi);
        } else {
            any_modifiers = true;
            grow(&q["cage_bbox"], &mut clo, &mut chi);
        }
        let mats = materials_used(o.stored_mesh());
        mats_all.extend(&mats);
        let st = l.stats.get(i);
        // A modifier stack: the stack and the evaluated (exported) counts
        // next to the cage counts above.
        let modifiers = if o.modifiers.is_empty() {
            Value::Null
        } else {
            let info = o.modifiers_info();
            let ev = o.evaluated();
            let tris: usize = ev
                .faces()
                .map(|f| ev.face_degree(f).saturating_sub(2))
                .sum();
            ev_faces += ev.num_faces() as u64;
            ev_tris += tris as u64;
            json!({
                "stack": info.stack, "stages": info.stages,
                "evaluated": {"vertices": ev.num_vertices(), "edges": ev.num_edges(),
                    "faces": ev.num_faces(), "triangles": tris},
            })
        };
        if modifiers.is_null() {
            ev_faces += c["faces"].as_u64().unwrap_or(0);
            ev_tris += c["triangles"].as_u64().unwrap_or(0);
        }
        objects.push(json!({
            "modifiers": modifiers,
            "name": name,
            "kind": if o.curve().is_some() { "curve" } else { o.content().kind() },
            "vertices": c["vertices"], "edges": c["edges"], "faces": c["faces"], "triangles": c["triangles"],
            "shells": c["shells"], "boundary_loops": c["boundary_loops"], "boundary_edges": boundary_edges(o.stored_mesh()),
            "closed": c["boundary_loops"] == json!(0),
            "bbox": q["bbox"],
            "cage_bbox": q["cage_bbox"],
            "animal": q["animal"],
            "attributes": attr_layers(o.stored_mesh()),
            "materials": mats.len(),
            "selection": {"domain": o.selection.domain, "count": o.selection.ids.len()},
            "skeleton": o.skeleton,
            "skinned": o.mesh.skin_weights().is_some(),
            "max_influences": o.mesh.skin_weights().map(|w| w.max_influences()),
            "import": st.map(|s| json!({
                "source_vertices": s.source_vertices, "source_triangles": s.source_triangles,
                "welded_vertices": s.welded_vertices, "nonmanifold_edges_cut": s.nonmanifold_edges,
                "split_vertices": s.split_vertices, "dropped_degenerate_faces": s.dropped_faces,
            })),
        }));
    }
    mats_all.sort_unstable();
    mats_all.dedup();
    let objs = query(&mut l.session, json!({"op":"query","include":["objects"]}));
    let skeletons = objs["skeletons"].clone();
    let materials = if l.doc.is_some() {
        doc_len(&l.doc, "materials")
    } else {
        mats_all.len()
    };
    let (morph_meshes, morph_total) = morph_targets(&l.doc);
    let bbox = bbox_json(lo, hi);
    let cage_bbox = if any_modifiers {
        bbox_json(clo, chi)
    } else {
        Value::Null
    };
    let skins = doc_len(&l.doc, "skins");
    let joints: usize = skeletons.as_array().map_or(0, |a| {
        a.iter()
            .map(|s| s["bones"].as_u64().unwrap_or(0) as usize)
            .sum()
    });
    let j = json!({
        "file": path,
        "format": l.format,
        "bytes": l.bytes,
        "objects": objects.len(),
        "totals": {"vertices": tv, "edges": te, "faces": tf, "triangles": tt,
            "evaluated_faces": ev_faces, "evaluated_triangles": ev_tris},
        "bbox": bbox,
        "cage_bbox": cage_bbox,
        "materials": materials,
        "skins": if l.doc.is_some() { skins } else { 0 },
        "skeletons": skeletons,
        "joints": joints,
        "morph_targets": {"meshes": morph_meshes, "targets": morph_total, "imported": false},
        "animations": doc_len(&l.doc, "animations"),
        "generator": l.doc.as_ref().and_then(|d| d["asset"]["generator"].as_str()).map(str::to_string),
        "object_details": objects,
    });
    let mut j = j;
    if let Some(si) = &l.session_info {
        j["session"] = si.clone();
    }

    let mut t = String::new();
    t.push_str(&format!("{path} ({}, {} bytes)\n", l.format, l.bytes));
    t.push_str(&format!(
        "  {} object(s): {tv} vertices, {te} edges, {tf} faces, {tt} triangles; {materials} material(s)\n",
        j["objects"]
    ));
    if !bbox.is_null() {
        t.push_str(&format!(
            "  bbox min {} max {} size {}\n",
            fmt3(&bbox["min"]),
            fmt3(&bbox["max"]),
            fmt3(&bbox["size"])
        ));
        if !cage_bbox.is_null() {
            t.push_str(&format!(
                "  (bbox is the evaluated modifier stacks, as exported; the cages: min {} max {} size {})\n",
                fmt3(&cage_bbox["min"]),
                fmt3(&cage_bbox["max"]),
                fmt3(&cage_bbox["size"])
            ));
        }
    }
    if let Some(si) = &l.session_info {
        t.push_str(&format!(
            "  session: {} logged command(s), undo {} / redo {} step(s), max_faces {}\n",
            si["logged_commands"],
            si["history"]["undo"],
            si["history"]["redo"],
            si["max_faces"]
                .as_u64()
                .map_or("default".to_string(), |m| m.to_string())
        ));
    }
    for o in j["object_details"].as_array().into_iter().flatten() {
        let closed = if o["closed"] == json!(true) {
            "closed".to_string()
        } else {
            format!(
                "open: {} boundary loop(s), {} boundary edges",
                o["boundary_loops"], o["boundary_edges"]
            )
        };
        t.push_str(&format!(
            "  '{}': {} verts, {} edges, {} faces ({} tris); {} shell(s), {closed}\n",
            o["name"].as_str().unwrap_or(""),
            o["vertices"],
            o["edges"],
            o["faces"],
            o["triangles"],
            o["shells"]
        ));
        if let Some(species) = o["animal"]["species"].as_str() {
            t.push_str(&format!(
                "      animal: {species}, version {} of its fields\n",
                o["animal"]["spec_version"]
            ));
        }
        if let Some(st) = o["modifiers"]["stack"].as_array() {
            let types: Vec<&str> = st.iter().filter_map(|m| m["type"].as_str()).collect();
            let ev = &o["modifiers"]["evaluated"];
            t.push_str(&format!(
                "      modifiers: {} -> evaluated (exported) {} verts, {} faces ({} tris); the counts above are the cage\n",
                types.join(" > "),
                ev["vertices"],
                ev["faces"],
                ev["triangles"]
            ));
        }
        let attrs: Vec<String> = o["attributes"]
            .as_object()
            .map(|m| {
                m.iter()
                    .map(|(k, v)| {
                        format!(
                            "{k}[{}]",
                            v.as_array()
                                .map(|a| a
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .collect::<Vec<_>>()
                                    .join(", "))
                                .unwrap_or_default()
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        t.push_str(&format!(
            "      attributes: {}\n",
            if attrs.is_empty() {
                "none".into()
            } else {
                attrs.join(" ")
            }
        ));
        if o["skinned"] == json!(true) {
            t.push_str(&format!(
                "      skinned to '{}', up to {} influences/vertex\n",
                o["skeleton"].as_str().unwrap_or("?"),
                o["max_influences"]
            ));
        }
        let im = &o["import"];
        if im["nonmanifold_edges_cut"].as_u64().unwrap_or(0)
            + im["split_vertices"].as_u64().unwrap_or(0)
            + im["dropped_degenerate_faces"].as_u64().unwrap_or(0)
            > 0
        {
            t.push_str(&format!(
                "      repaired on import: {} non-manifold edges cut, {} vertices split, {} degenerate faces dropped\n",
                im["nonmanifold_edges_cut"], im["split_vertices"], im["dropped_degenerate_faces"]
            ));
        }
    }
    match skeletons.as_array().filter(|a| !a.is_empty()) {
        Some(a) => {
            for s in a {
                t.push_str(&format!(
                    "  skeleton '{}': {} joints\n",
                    s["name"].as_str().unwrap_or(""),
                    s["bones"]
                ));
            }
        }
        None => t.push_str("  skeletons: none\n"),
    }
    if morph_total > 0 {
        t.push_str(&format!("  morph targets: {morph_total} on {morph_meshes} mesh(es) (meshforge does not import them)\n"));
    } else {
        t.push_str("  morph targets: none\n");
    }
    if j["animations"] != json!(0) {
        t.push_str(&format!(
            "  animations: {} (not imported)\n",
            j["animations"]
        ));
    }
    Ok(Out { json: j, text: t })
}

struct Problem {
    severity: &'static str,
    kind: &'static str,
    object: Option<String>,
    message: String,
    fix: String,
}

fn skin_checks(name: &str, m: &Mesh, skel: Option<&Skeleton>, out: &mut Vec<Problem>) {
    let Some(w) = m.skin_weights() else { return };
    let p = |severity, kind, message: String, fix: &str| Problem {
        severity,
        kind,
        object: Some(name.to_string()),
        message,
        fix: fix.to_string(),
    };
    let Some(skel) = skel else {
        out.push(p("error", "skin_without_skeleton", format!("'{name}' has skin weights but no skeleton"), "re-export with the armature/skin included, or re-weight it with 'meshforge weights --skeleton-from rig.glb'"));
        return;
    };
    if let Err(e) = skel.validate() {
        out.push(p("error", "bad_skeleton", format!("skeleton of '{name}' is invalid: {e}"), "fix the bone hierarchy/bind pose in the source (parents before children, invertible bind matrices)"));
    }
    let (mut unweighted, mut bad_sum, mut bad_joint) = (0usize, 0usize, 0usize);
    for v in m.vertices() {
        let infl = w.get(v.index());
        if infl.is_empty() {
            unweighted += 1;
            continue;
        }
        let s: f32 = infl.iter().map(|i| i.weight).sum();
        if (s - 1.0).abs() > 1e-3 {
            bad_sum += 1;
        }
        if infl.iter().any(|i| i.bone as usize >= skel.len()) {
            bad_joint += 1;
        }
    }
    if bad_joint > 0 {
        out.push(p("error", "joint_out_of_range", format!("{bad_joint} vertices of '{name}' use joints the skeleton ({} joints) does not have", skel.len()), "re-weight with 'meshforge weights' or 'meshforge transfer'"));
    }
    if unweighted > 0 {
        out.push(p("warning", "unweighted_vertices", format!("{unweighted} vertices of '{name}' have no skin weights and will not follow any bone"), "re-weight with 'meshforge weights body.glb --skeleton-from rig.glb --out fixed.glb'"));
    }
    if bad_sum > 0 {
        out.push(p(
            "warning",
            "weights_not_normalized",
            format!("{bad_sum} vertices of '{name}' have weights that do not sum to 1"),
            "normalize weights in the source, or re-weight with 'meshforge weights'",
        ));
    }
}

pub fn validate(path: &str) -> CliResult<Out> {
    let mut l = load(path)?;
    let mut probs: Vec<Problem> = Vec::new();
    for (i, name) in l.names.clone().iter().enumerate() {
        let q = query(
            &mut l.session,
            json!({"op":"query","object":name,"include":["counts","bbox","validate"]}),
        );
        let o = l.session.object(name).expect("just imported");
        let m = o.stored_mesh();
        let obj = Some(name.clone());
        if let Some(st) = l.stats.get(i) {
            if st.nonmanifold_edges + st.split_vertices > 0 {
                probs.push(Problem { severity: "warning", kind: "non_manifold", object: obj.clone(),
                    message: format!("'{name}' is non-manifold: {} edges were shared by 3+ faces or had inconsistent winding (cut on import), {} vertices split", st.nonmanifold_edges, st.split_vertices),
                    fix: "in the source, remove duplicate/internal faces, make face winding (normals) consistent, and separate touching parts; seams remain where edges were cut. After import, merge_by_distance welds coincident vertices".into() });
            }
            if st.dropped_faces > 0 {
                probs.push(Problem { severity: "warning", kind: "degenerate_faces", object: obj.clone(),
                    message: format!("{} degenerate faces of '{name}' (repeated vertices) were dropped on import", st.dropped_faces),
                    fix: "remove zero-area faces in the source (merge by distance, then delete loose geometry)".into() });
            }
        }
        // Broken connectivity: the importer repairs files and every edit
        // keeps the mesh valid, so this one really is a meshforge bug.
        if let Err(errs) = m.validate() {
            let (msg, fix) = if l.format == "mfs" {
                ("a meshforge edit left broken connectivity", "this is a meshforge bug: please report the session file (its command log reproduces it); undo the last command to get a valid mesh back")
            } else {
                ("the importer left broken connectivity", "this is a meshforge bug (the importer repairs non-manifold input): please report the file; re-exporting it from the source tool may avoid it")
            };
            let shown: Vec<String> = errs.iter().take(4).map(|e| e.to_string()).collect();
            probs.push(Problem {
                severity: "error",
                kind: "invalid_topology",
                object: obj.clone(),
                message: format!(
                    "'{name}': {msg}: {} problem(s), e.g. {}",
                    errs.len(),
                    shown.join("; ")
                ),
                fix: fix.into(),
            });
        }
        let v = &q["validate"];
        let si = v["self_intersections"].as_u64().unwrap_or(0);
        if si > 0 {
            let lower = if v["self_intersections_sampled"].is_string() {
                "at least "
            } else {
                ""
            };
            probs.push(Problem { severity: "error", kind: "self_intersection", object: obj.clone(),
                message: format!("{lower}{si} face pairs of one connected surface of '{name}' pass through each other (e.g. faces {})", v["self_intersection_pairs"]),
                fix: "an unclamped bevel or a folded inset does this: redo it with clamp: true or a smaller width. Parts welded into one surface that overlap: boolean union them instead. A solidify thicker than the gaps folds the inner shell: use a smaller thickness. query {\"include\":[\"faces\"],\"faces\":[ids]} shows where those faces are".into() });
        }
        let tv = v["touching_vertices"].as_u64().unwrap_or(0);
        if tv > 0 {
            let plus = if v["touching_vertices_capped"] == true { "+" } else { "" };
            probs.push(Problem { severity: "warning", kind: "touching_vertices", object: obj.clone(),
                message: format!("{tv}{plus} vertex pairs of one surface of '{name}' sit at the same spot without sharing an edge (e.g. vertices {}): the surface pinches onto itself, so it is not watertight; tools that weld by distance see edges with 3+ faces there", v["touching_vertex_pairs"]),
                fix: "a boolean of parts that only touch along a face leaves this (a zero-thickness wall): redo it with the parts overlapping a little (move one by 0.001); fine for rendering, but not for 3D printing or further booleans. query {\"include\":[\"vertices\"],\"vertices\":[ids]} shows where they are".into() });
        }
        // Separate parts overlapping (kitbashing): normal in game props.
        let op = v["overlapping_parts"].as_u64().unwrap_or(0);
        if op > 0 {
            let lower = if v["self_intersections_sampled"].is_string() {
                "at least "
            } else {
                ""
            };
            probs.push(Problem { severity: "warning", kind: "overlapping_parts", object: obj.clone(),
                message: format!("{lower}{op} face pairs of separate parts of '{name}' overlap (e.g. faces {})", v["overlapping_part_pairs"]),
                fix: "fine for games (overlapping kitbashed parts render correctly); boolean union them if they must be one watertight surface (3D printing, booleans, solidify)".into() });
        }
        let degenerate = v["degenerate_edges"].as_u64().unwrap_or(0);
        if degenerate > 0 {
            probs.push(Problem { severity: "warning", kind: "zero_length_edges", object: obj.clone(),
                message: format!("{degenerate} edges of '{name}' have (almost) zero length (e.g. {})", v["degenerate_edge_ids"]),
                fix: "merge_by_distance on the object welds them (or merge by distance in the source)".into() });
        }
        let nonfinite = m
            .vertices()
            .filter(|&v| m.position(v).iter().any(|x| !x.is_finite()))
            .count();
        if nonfinite > 0 {
            probs.push(Problem {
                severity: "error",
                kind: "non_finite_positions",
                object: obj.clone(),
                message: format!("{nonfinite} vertices of '{name}' have NaN or infinite positions"),
                fix: "fix or delete those vertices in the source".into(),
            });
        }
        let isolated = m
            .vertices()
            .filter(|&v| m.vertex_halfedge(v).is_none())
            .count();
        if isolated > 0 {
            probs.push(Problem {
                severity: "warning",
                kind: "isolated_vertices",
                object: obj.clone(),
                message: format!("{isolated} vertices of '{name}' belong to no face"),
                fix: "delete loose vertices in the source".into(),
            });
        }
        // The checks below look at the object's own mesh (the cage).
        let own_box = if q["cage_bbox"].is_null() {
            &q["bbox"]
        } else {
            &q["cage_bbox"]
        };
        let diag = own_box["size"].as_array().map_or(0.0, |s| {
            s.iter()
                .map(|x| x.as_f64().unwrap_or(0.0).powi(2))
                .sum::<f64>()
                .sqrt()
        });
        let tiny = (diag * diag * 1e-12).max(1e-30);
        let zero_area = m
            .faces()
            .filter(|&f| {
                let vs: Vec<[f32; 3]> = m.face_vertices(f).map(|v| m.position(v)).collect();
                let mut a = [0f64; 3];
                for k in 1..vs.len().saturating_sub(1) {
                    let e1: Vec<f64> = (0..3).map(|j| f64::from(vs[k][j] - vs[0][j])).collect();
                    let e2: Vec<f64> = (0..3).map(|j| f64::from(vs[k + 1][j] - vs[0][j])).collect();
                    a[0] += e1[1] * e2[2] - e1[2] * e2[1];
                    a[1] += e1[2] * e2[0] - e1[0] * e2[2];
                    a[2] += e1[0] * e2[1] - e1[1] * e2[0];
                }
                (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt() * 0.5 <= tiny
            })
            .count();
        if zero_area > 0 {
            probs.push(Problem { severity: "warning", kind: "zero_area_faces", object: obj.clone(),
                message: format!("{zero_area} faces of '{name}' have (almost) zero area"),
                fix: "they shade badly and break normals; merge_by_distance on the object, or clean them up in the source".into() });
        }
        let loops = q["counts"]["boundary_loops"].as_u64().unwrap_or(0);
        if loops > 0 {
            probs.push(Problem { severity: "info", kind: "open_mesh", object: obj.clone(),
                message: format!("'{name}' is open: {loops} boundary loop(s) (holes or open edges)"),
                fix: "fine for planes, cloth and cards; a solid prop should be closed (fill the holes in the source)".into() });
        }
        if diag > 1000.0 || (diag > 0.0 && diag < 0.001) {
            probs.push(Problem { severity: "info", kind: "scale", object: obj.clone(),
                message: format!("'{name}' is {diag:.4} units across"),
                fix: "glTF units are metres; check the export scale (centimetre files look 100x too big)".into() });
        }
        let skel = o.skeleton.as_deref().and_then(|s| l.session.skeleton(s));
        skin_checks(name, m, skel, &mut probs);
    }
    let (morph_meshes, morph_total) = morph_targets(&l.doc);
    if morph_total > 0 {
        probs.push(Problem { severity: "warning", kind: "morph_targets_dropped", object: None,
            message: format!("the file has {morph_total} morph targets on {morph_meshes} mesh(es); meshforge does not import them"),
            fix: "they are lost if this file is re-exported by meshforge; keep the original for blend shapes".into() });
    }
    let anims = doc_len(&l.doc, "animations");
    if anims > 0 {
        probs.push(Problem {
            severity: "warning",
            kind: "animations_dropped",
            object: None,
            message: format!("the file has {anims} animation(s); meshforge does not import them"),
            fix: "they are lost if this file is re-exported by meshforge".into(),
        });
    }
    let errors = probs.iter().filter(|p| p.severity == "error").count();
    let warnings = probs.iter().filter(|p| p.severity == "warning").count();
    let list: Vec<Value> = probs
        .iter()
        .map(|p| json!({"severity": p.severity, "kind": p.kind, "object": p.object, "message": p.message, "fix": p.fix}))
        .collect();
    let mut t = format!(
        "{path}: {} ({errors} error(s), {warnings} warning(s))\n",
        if errors == 0 { "valid" } else { "INVALID" }
    );
    for p in &probs {
        t.push_str(&format!(
            "  {}: {}\n      fix: {}\n",
            p.severity, p.message, p.fix
        ));
    }
    let j = json!({"file": path, "valid": errors == 0, "errors": errors, "warnings": warnings, "objects": l.names, "problems": list});
    if errors > 0 {
        let mut e = CliError::command("invalid", format!("{path} has {errors} error(s)"))
            .hint("see each problem's fix; 'meshforge validate --json' lists them as data");
        if let Value::Object(m) = j {
            e.body = Box::new(m);
        }
        eprint!("{t}");
        return Err(e);
    }
    Ok(Out { json: j, text: t })
}
