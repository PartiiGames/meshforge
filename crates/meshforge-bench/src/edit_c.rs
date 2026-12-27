//! Wave-6 edit cases (edit-c track): `edge_slide`, `vertex_slide`,
//! `proportional_move`, `knife`, `knife_project`, `bridge_chains`,
//! `bridge_curve`, `bridge_merge` and `limited_dissolve_delimit`. The
//! generator, the element picks and the outlines mirror the ones in
//! `bench-blender/edit_c_bench.py`.

use crate::{f, timed, u, Input, Runner};
use meshforge::attr::{AttrData, AttrDomain, MATERIAL, UV0};
use meshforge::ops::{
    bridge_chains, bridge_loops, edge_slide, knife_project, knife_surface, limited_dissolve_with,
    proportional_transform, proportional_weights, vertex_slide, BridgeCurve, BridgeOptions,
    Delimit, EdgeSlideOptions, Falloff, KnifeEnds, KnifeOptions, KnifeProjectOptions, SlideError,
    VertexSlideOptions, WeightedTransform,
};
use meshforge::{HalfEdgeId, Mesh, VertId};
use serde_json::{json, Value};

/// Generators of this module (`None`: not ours).
pub fn gen(name: &str, p: &Value) -> Option<Result<Input, String>> {
    (name == "two_tubes").then(|| two_tubes(p))
}

/// Two open tubes at a right angle, `bend` from the origin (see the Python
/// twin).
fn two_tubes(p: &Value) -> Result<Input, String> {
    let (s, r) = (u(p, "segments")?, u(p, "rows")?);
    let (radius, bend, length) = (f(p, "radius", 1.0), f(p, "bend", 3.0), f(p, "length", 2.0));
    let mut g = Input::new();
    let ring = |g: &mut Input, at: &dyn Fn(f64, f64) -> [f64; 3]| {
        for i in 0..s {
            let a = std::f64::consts::TAU * i as f64 / s as f64;
            let q = at(a.cos() * radius, a.sin() * radius);
            g.p(q[0], q[1], q[2]);
        }
    };
    for k in 0..=r {
        let z = -length * (1.0 - k as f64 / r as f64);
        ring(&mut g, &|c, n| [bend + c, n, z]);
    }
    for k in 0..=r {
        let x = -length * k as f64 / r as f64;
        ring(&mut g, &|c, n| [x, n, bend + c]);
    }
    for t in 0..2 {
        for k in 0..r {
            let a = (t * (r + 1) + k) * s;
            for i in 0..s {
                let j = (i + 1) % s;
                g.face(&[a + i, a + j, a + s + j, a + s + i]);
            }
        }
    }
    Ok(g)
}

/// UVs equal to the vertices' x and y.
fn planar_uvs(m: &mut Mesh) -> Result<(), String> {
    let uv = (0..m.halfedge_slots() as u32)
        .map(|h| {
            let h = HalfEdgeId::new(h);
            if m.is_halfedge_alive(h) {
                let p = m.position(m.from_vertex(h));
                [p[0], p[1]]
            } else {
                [0.0; 2]
            }
        })
        .collect();
    m.set_attr(AttrDomain::Corner, UV0, AttrData::Vec2(uv))
        .map(|_| ())
        .map_err(|_| "UV layer refused".to_string())
}

/// Largest distance of a corner's UV from its vertex's x and y.
fn uv_drift(m: &Mesh) -> f64 {
    let Some(uv) = m.attr(AttrDomain::Corner, UV0).and_then(|a| a.as_vec2()) else {
        return f64::NAN;
    };
    let mut worst = 0.0f64;
    for x in m.faces() {
        for h in m.face_halfedges(x) {
            let (p, q) = (m.position(m.from_vertex(h)), uv[h.index()]);
            worst = worst.max(((q[0] - p[0]) as f64).hypot((q[1] - p[1]) as f64));
        }
    }
    worst
}

/// The cutter's outline points in X and Y.
fn outline(p: &Value) -> Result<Vec<[f64; 2]>, String> {
    let (n, r) = (u(p, "points")?, f(p, "radius", 0.8));
    match p["shape"].as_str() {
        Some("circle") => Ok((0..n)
            .map(|i| {
                let a = std::f64::consts::TAU * (i as f64 + 0.3) / n as f64;
                [r * a.cos() + 0.013, r * a.sin() + 0.007]
            })
            .collect()),
        Some("zigzag") => Ok((0..n)
            .map(|i| {
                let y = if i % 2 == 1 { 0.31 } else { -0.27 };
                [-r + 2.0 * r * i as f64 / (n - 1) as f64, y * r]
            })
            .collect()),
        s => Err(format!("unknown shape {s:?}")),
    }
}

/// The two open loops, or an error.
fn two_loops(m: &Mesh) -> Result<[Vec<HalfEdgeId>; 2], String> {
    let l = m.boundary_loops();
    let n = l.len();
    <[Vec<HalfEdgeId>; 2]>::try_from(l).map_err(|_| format!("{n} open loops, need 2"))
}

/// Prepares `op` (`None`: not one of this module's).
pub fn prepare(op: &str, p: &Value, input: &Value) -> Option<Result<(String, Runner), String>> {
    const OPS: [&str; 9] = [
        "edge_slide",
        "vertex_slide",
        "proportional_move",
        "knife",
        "knife_project",
        "bridge_chains",
        "bridge_curve",
        "bridge_merge",
        "limited_dissolve_delimit",
    ];
    OPS.contains(&op).then(|| prepare_inner(op, p, input))
}

fn prepare_inner(op: &str, p: &Value, input: &Value) -> Result<(String, Runner), String> {
    let q = input.get("params").cloned().unwrap_or(json!({}));
    let p = p.clone();
    let factor = f(&p, "factor", 0.5) as f32;
    let cuts = p.get("cuts").and_then(Value::as_u64).unwrap_or(0) as u32;
    Ok(match op {
        "edge_slide" => {
            let (n, k) = (u(&q, "n")?, u(&p, "every")?);
            let minus: Vec<u32> = p["minus_x_columns"]
                .as_array()
                .ok_or("minus_x_columns missing")?
                .iter()
                .filter_map(|x| x.as_u64().map(|x| x as u32))
                .collect();
            (
                "meshforge::ops::edge_slide, one call per side (corner layers carried)".into(),
                Box::new(move |mut m| {
                    planar_uvs(&mut m)?;
                    let es: Vec<HalfEdgeId> = (0..=n)
                        .filter(|i| i % k == k / 2)
                        .flat_map(|i| (0..n).map(move |j| j * (n + 1) + i))
                        .map(|a| m.find_halfedge(VertId::new(a), VertId::new(a + n + 1)))
                        .collect::<Option<_>>()
                        .ok_or("missing edge")?;
                    // The sides Blender takes: -X for the columns listed.
                    let (left, right): (Vec<_>, Vec<_>) = es
                        .into_iter()
                        .partition(|&h| minus.contains(&(m.from_vertex(h).raw() % (n + 1))));
                    let (t, r) = timed(|| {
                        let mut moved = 0;
                        for (es, x) in [(&left, -1.0), (&right, 1.0)] {
                            let opts = EdgeSlideOptions {
                                factor,
                                toward: Some([x, 0.0, 0.0]),
                                ..Default::default()
                            };
                            moved += edge_slide(&mut m, es, &opts)?.moved.len();
                        }
                        Ok::<_, SlideError>(moved)
                    });
                    let moved = r.map_err(|e| e.to_string())?;
                    let x = json!({"moved": moved, "uv_drift_max": uv_drift(&m)});
                    Ok((t, m, x))
                }),
            )
        }
        "vertex_slide" => {
            let (n, k) = (u(&q, "n")?, u(&p, "every")?);
            (
                "meshforge::ops::vertex_slide (corner layers carried)".into(),
                Box::new(move |mut m| {
                    planar_uvs(&mut m)?;
                    let on = |i: &u32| i % k == k / 2;
                    // Towards +X, the edge Blender picks here.
                    let vs: Vec<(VertId, VertId)> = (0..n)
                        .filter(on)
                        .flat_map(|j| (0..n).filter(on).map(move |i| j * (n + 1) + i))
                        .map(|a| (VertId::new(a), VertId::new(a + 1)))
                        .collect();
                    let opts = VertexSlideOptions {
                        factor,
                        ..Default::default()
                    };
                    let (t, r) = timed(|| vertex_slide(&mut m, &vs, &opts));
                    let r = r.map_err(|e| e.to_string())?;
                    let x = json!({"moved": r.moved.len(), "uv_drift_max": uv_drift(&m)});
                    Ok((t, m, x))
                }),
            )
        }
        "proportional_move" => {
            let ids: Vec<VertId> = p["vertices"]
                .as_array()
                .ok_or("vertices missing")?
                .iter()
                .filter_map(Value::as_u64)
                .map(|v| VertId::new(v as u32))
                .collect();
            if p["falloff"] != "smooth" {
                return Err("only the smooth falloff is set up here".into());
            }
            let t: Vec<f32> = p["translate"]
                .as_array()
                .ok_or("translate missing")?
                .iter()
                .filter_map(Value::as_f64)
                .map(|x| x as f32)
                .collect();
            let by = WeightedTransform {
                translate: t.try_into().map_err(|_| "translate needs 3 numbers")?,
                ..Default::default()
            };
            let radius = f(&p, "radius", 1.0) as f32;
            let connected = p["connected"] == true;
            let flat = input["generator"] == "grid";
            (
                "meshforge::ops::{proportional_weights, proportional_transform}".into(),
                Box::new(move |mut m| {
                    let start: Vec<[f32; 3]> = if flat { m.positions().to_vec() } else { vec![] };
                    let (t, n) = timed(|| {
                        let w = proportional_weights(&m, &ids, radius, Falloff::Smooth, connected);
                        proportional_transform(&mut m, &w, &by);
                        w.len()
                    });
                    let mut x = json!({ "touched": n });
                    if flat {
                        // On a flat grid the way over the surface is the
                        // straight line: the exact result is known.
                        let c = start[ids[0].index()];
                        let mut worst = 0.0f64;
                        for v in m.vertices() {
                            let (p, q) = (m.position(v), start[v.index()]);
                            let d = ((q[0] - c[0]) as f64).hypot((q[1] - c[1]) as f64);
                            let s = (1.0 - d / radius as f64).max(0.0);
                            let w = s * s * (3.0 - 2.0 * s);
                            for k in 0..3 {
                                let e = p[k] as f64 - q[k] as f64 - w * by.translate[k] as f64;
                                worst = worst.max(e.abs());
                            }
                        }
                        x["flat_err_max"] = json!(worst);
                    }
                    Ok((t, m, x))
                }),
            )
        }
        "knife" | "knife_project" => {
            let pts: Vec<[f32; 3]> = outline(&p)?
                .into_iter()
                .map(|[x, y]| [x as f32, y as f32, 0.0])
                .collect();
            let closed = p["closed"] == true;
            let project = op == "knife_project";
            (
                format!(
                    "meshforge::ops::{}",
                    if project {
                        "knife_project"
                    } else {
                        "knife_surface"
                    }
                ),
                Box::new(move |mut m| {
                    let (t, r) = timed(|| {
                        if project {
                            let opts = KnifeProjectOptions {
                                direction: [0.0, 0.0, -1.0],
                                closed,
                                ..Default::default()
                            };
                            knife_project(&mut m, &pts, &opts)
                        } else {
                            let opts = KnifeOptions {
                                closed,
                                ends: KnifeEnds::Join,
                                threshold: None,
                            };
                            knife_surface(&mut m, &pts, &opts)
                        }
                    });
                    let r = r.map_err(|e| e.to_string())?;
                    let x = json!({
                        "new_vertices": r.new_vertices.len(),
                        "cut_edges": r.cut_edges.len(),
                        "split_faces": r.split_faces,
                        "trimmed": r.trimmed,
                        "skipped": r.skipped,
                    });
                    Ok((t, m, x))
                }),
            )
        }
        "bridge_chains" => {
            let opts = BridgeOptions {
                cuts,
                ..Default::default()
            };
            (
                "meshforge::ops::bridge_chains".into(),
                Box::new(move |mut m| {
                    // Untimed (Blender's edges are selected untimed too):
                    // the run of each loop with both ends at y >= 0.
                    let up = |h: &HalfEdgeId| {
                        m.position(m.from_vertex(*h))[1] >= -1e-6
                            && m.position(m.to_vertex(*h))[1] >= -1e-6
                    };
                    let [a, b] = two_loops(&m)?.map(|mut l| {
                        let n = l.len();
                        let s = (0..n).find(|&i| up(&l[i]) && !up(&l[(i + n - 1) % n]));
                        l.rotate_left(s.unwrap_or(0));
                        let k = l.iter().take_while(|h| up(h)).count();
                        l.truncate(k);
                        l
                    });
                    let (t, r) = timed(|| bridge_chains(&mut m, &a, &b, &opts));
                    let r = r.map_err(|e| e.to_string())?;
                    let x = json!({"faces": r.faces.len(), "chain": a.len()});
                    Ok((t, m, x))
                }),
            )
        }
        "bridge_curve" | "bridge_merge" => {
            let merge = op == "bridge_merge";
            let opts = if merge {
                BridgeOptions {
                    merge: Some(f(&p, "merge_at", 0.5) as f32),
                    ..Default::default()
                }
            } else {
                BridgeOptions {
                    cuts,
                    curve: BridgeCurve::Path,
                    smoothness: f(&p, "smoothness", 1.0) as f32,
                    ..Default::default()
                }
            };
            let (bend, radius) = (f(&q, "bend", 3.0), f(&q, "radius", 1.0));
            (
                format!(
                    "meshforge::ops::bridge_loops ({})",
                    if merge { "merge" } else { "path curve" }
                ),
                Box::new(move |mut m| {
                    let (t, r) = timed(|| {
                        let (a, b) = if merge {
                            let [a, b] = two_loops(&m)?;
                            (a[0], b[0])
                        } else {
                            // The rims at the bend: z = 0 and x = 0.
                            let l = m.boundary_loops();
                            let rim = |k: usize| {
                                let on = |h: &HalfEdgeId| m.position(m.from_vertex(*h))[k] == 0.0;
                                l.iter().find(|l| l.iter().all(on)).map(|l| l[0])
                            };
                            (rim(2).ok_or("no rim A")?, rim(0).ok_or("no rim B")?)
                        };
                        bridge_loops(&mut m, a, b, &opts).map_err(|e| e.to_string())
                    });
                    let r = r?;
                    if merge {
                        return Ok((t, m, json!({ "merged": r.merged })));
                    }
                    // Distance of the new rings from the quarter torus.
                    let (mut worst, mut sum) = (0.0f64, 0.0);
                    for &v in &r.new_vertices {
                        let p = m.position(v).map(f64::from);
                        let d = ((p[0].hypot(p[2]) - bend).hypot(p[1]) - radius).abs();
                        worst = worst.max(d);
                        sum += d;
                    }
                    let mean = sum / r.new_vertices.len().max(1) as f64;
                    let x = json!({"torus_err_max": worst, "torus_err_mean": mean});
                    Ok((t, m, x))
                }),
            )
        }
        "limited_dissolve_delimit" => {
            let n = u(&q, "n")?;
            let (s, k) = (u(&p, "seam_every")?, u(&p, "material_every")?);
            let a = (f(&p, "angle_deg", 5.0) as f32).to_radians();
            (
                "meshforge::ops::limited_dissolve_with (seam, material)".into(),
                Box::new(move |mut m| {
                    for i in (1..n).filter(|i| i % s == 0) {
                        for j in 0..n {
                            let a = j * (n + 1) + i;
                            let h = m
                                .find_halfedge(VertId::new(a), VertId::new(a + n + 1))
                                .ok_or("missing edge")?;
                            m.set_seam(h.edge(), true);
                        }
                    }
                    let mats = (0..n * n).map(|x| (x / n / k) as i32).collect();
                    m.set_attr(AttrDomain::Face, MATERIAL, AttrData::I32(mats))
                        .map_err(|_| "material layer refused")?;
                    let d = Delimit {
                        seam: true,
                        material: true,
                        ..Default::default()
                    };
                    let (t, r) = timed(|| limited_dissolve_with(&mut m, a, &d));
                    Ok((t, m, json!({ "faces": r.faces.len() })))
                }),
            )
        }
        o => return Err(format!("edit_c: unknown op {o}")),
    })
}
