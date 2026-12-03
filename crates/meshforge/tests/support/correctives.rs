//! Test-only evaluator of hlab's corrective shapes (eval harness, never the
//! library API), written from hlab's `out/modelii-baseline/CORRECTIVES.md`
//! spec: morph targets added in bind space before skinning,
//! `v = skin(rest + Σ wᵢ Δᵢ)`. Weights come from the clip's `weights`
//! track, then every runtime rule in `meshes[0].extras.hlab_correctives`
//! overwrites its own targets (`hinge`, `flex`, `shoulder_grid`,
//! `knuckle_curl`, `fist_curl`; the face-only `4b(1-b)` is skipped).
//! The input files are all-rights-reserved and never committed; nothing
//! here writes a file.
#![allow(dead_code)]

use super::gltf_anim::Glb;
use meshforge::math::{dot, length, mat4_inverse, mat4_mul, normalize, sub, Mat4};
use meshforge::{Point3, Skeleton};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Clone)]
pub struct Correctives {
    pub names: Vec<String>,
    /// Per target: (imported vertex, delta).
    pub deltas: Vec<Vec<(u32, Point3)>>,
    pub rules: Vec<Value>,
    mesh_node: Option<usize>,
}

fn quat_rotate(q: [f32; 4], v: Point3) -> Point3 {
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    let u = [x, y, z];
    let c1 = [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ];
    let c1 = [c1[0] + w * v[0], c1[1] + w * v[1], c1[2] + w * v[2]];
    let c2 = [
        u[1] * c1[2] - u[2] * c1[1],
        u[2] * c1[0] - u[0] * c1[2],
        u[0] * c1[1] - u[1] * c1[0],
    ];
    [v[0] + 2.0 * c2[0], v[1] + 2.0 * c2[1], v[2] + 2.0 * c2[2]]
}

/// Rotation part of `m` (columns normalised), as a 3×3 in column-major.
fn rot3(m: &Mat4) -> [Point3; 3] {
    [0, 1, 2].map(|c| normalize([m[4 * c], m[4 * c + 1], m[4 * c + 2]]))
}

/// `R⁻¹ v` for a rotation `R` (= Rᵀ v).
fn inv_rot(r: &[Point3; 3], v: Point3) -> Point3 {
    [dot(r[0], v), dot(r[1], v), dot(r[2], v)]
}

fn rot_angle(a: &[Point3; 3], b: &[Point3; 3]) -> f32 {
    // Angle of aᵀ b: trace = Σ_c dot(a_c, b_c).
    let tr = dot(a[0], b[0]) + dot(a[1], b[1]) + dot(a[2], b[2]);
    ((tr - 1.0) * 0.5).clamp(-1.0, 1.0).acos()
}

fn smoothstep(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

fn b64(c: u8) -> f32 {
    let d = match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'-' => 62,
        _ => 63,
    };
    d as f32 / 63.0
}

fn find(s: &Skeleton, name: &str) -> Option<usize> {
    let base = name
        .rsplit(':')
        .next()
        .unwrap_or(name)
        .trim_start_matches("mixamorig");
    s.bones.iter().position(|b| {
        let n = b.name.rsplit(':').next().unwrap_or(&b.name);
        n.trim_start_matches("mixamorig") == base
    })
}

impl Correctives {
    /// From decoded parts (targets matched to the imported vertices by the
    /// caller): no clip, so `clip_weights` gives zeros.
    pub fn from_parts(names: Vec<String>, deltas: Vec<Vec<(u32, Point3)>>, rules: Vec<Value>) -> Correctives {
        Correctives { names, deltas, rules, mesh_node: None }
    }

    /// Reads the targets and rules; `imported` are the importer's (welded)
    /// positions, matched to the glTF vertices by exact position.
    pub fn load(g: &Glb, imported: &[Point3]) -> Option<Correctives> {
        let mesh = &g.json["meshes"][0];
        let prim = &mesh["primitives"][0];
        let names: Vec<String> = mesh["extras"]["targetNames"]
            .as_array()?
            .iter()
            .map(|x| x.as_str().unwrap_or("").to_string())
            .collect();
        let (_, gpos) = g.accessor(prim["attributes"]["POSITION"].as_u64()? as usize)?;
        let key = |p: Point3| p.map(f32::to_bits);
        let mut of: HashMap<[u32; 3], u32> = HashMap::new();
        for (i, p) in imported.iter().enumerate() {
            of.entry(key(*p)).or_insert(i as u32);
        }
        let gmap: Vec<Option<u32>> = gpos
            .chunks(3)
            .map(|c| of.get(&key([c[0], c[1], c[2]])).copied())
            .collect();
        let mut deltas = Vec::new();
        for t in prim["targets"].as_array()? {
            let a = t["POSITION"].as_u64()? as usize;
            let d = sparse_vec3(g, a)?;
            let mut out: Vec<(u32, Point3)> = Vec::with_capacity(d.len());
            let mut seen = std::collections::HashSet::new();
            for (gv, dv) in d {
                if let Some(Some(iv)) = gmap.get(gv as usize) {
                    if seen.insert(*iv) {
                        out.push((*iv, dv));
                    }
                }
            }
            deltas.push(out);
        }
        let rules = mesh["extras"]["hlab_correctives"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let mesh_node = g.json["nodes"]
            .as_array()?
            .iter()
            .position(|n| n["mesh"].as_u64() == Some(0));
        Some(Correctives {
            names,
            deltas,
            rules,
            mesh_node,
        })
    }

    /// [`Self::load`] over every primitive of the mesh (the shipped files
    /// carry the same targets on the skin, clothes and hair primitives).
    pub fn load_all_prims(g: &Glb, imported: &[Point3]) -> Option<Correctives> {
        let mut c = Self::load(g, imported)?;
        let mesh = &g.json["meshes"][0];
        let key = |p: Point3| p.map(f32::to_bits);
        let mut of: HashMap<[u32; 3], u32> = HashMap::new();
        for (i, p) in imported.iter().enumerate() {
            of.entry(key(*p)).or_insert(i as u32);
        }
        for prim in mesh["primitives"].as_array()?.iter().skip(1) {
            let (_, gpos) = g.accessor(prim["attributes"]["POSITION"].as_u64()? as usize)?;
            let gmap: Vec<Option<u32>> = gpos
                .chunks(3)
                .map(|q| of.get(&key([q[0], q[1], q[2]])).copied())
                .collect();
            for (k, t) in prim["targets"].as_array()?.iter().enumerate() {
                let Some(out) = c.deltas.get_mut(k) else { break };
                let a = t["POSITION"].as_u64()? as usize;
                let mut seen: std::collections::HashSet<u32> = out.iter().map(|x| x.0).collect();
                for (gv, dv) in sparse_vec3(g, a)? {
                    if let Some(Some(iv)) = gmap.get(gv as usize) {
                        if seen.insert(*iv) {
                            out.push((*iv, dv));
                        }
                    }
                }
            }
        }
        Some(c)
    }

    /// Clip `weights` track of the mesh node at time `t` (zeros if none).
    pub fn clip_weights(&self, g: &Glb, ai: usize, t: f32) -> Vec<f32> {
        let mut w = vec![0f32; self.names.len()];
        let an = &g.json["animations"][ai];
        let Some(chs) = an["channels"].as_array() else {
            return w;
        };
        for ch in chs {
            if ch["target"]["path"].as_str() != Some("weights")
                || ch["target"]["node"].as_u64().map(|x| x as usize) != self.mesh_node
            {
                continue;
            }
            let s = &an["samplers"][ch["sampler"].as_u64().unwrap_or(0) as usize];
            let (Some((_, times)), Some((_, vals))) = (
                s["input"].as_u64().and_then(|i| g.accessor(i as usize)),
                s["output"].as_u64().and_then(|i| g.accessor(i as usize)),
            ) else {
                continue;
            };
            if times.is_empty() {
                continue;
            }
            let nt = self.names.len();
            let k = times.partition_point(|&x| x <= t).clamp(1, times.len()) - 1;
            let k1 = (k + 1).min(times.len() - 1);
            let a = if k1 == k {
                0.0
            } else {
                ((t - times[k]) / (times[k1] - times[k])).clamp(0.0, 1.0)
            };
            for i in 0..nt {
                let (x0, x1) = (
                    vals.get(k * nt + i).copied().unwrap_or(0.0),
                    vals.get(k1 * nt + i).copied().unwrap_or(0.0),
                );
                w[i] = x0 + a * (x1 - x0);
            }
        }
        w
    }

    /// Runtime rules on top of `w`, for world matrices `pose` (skeleton
    /// order; the rest frames are the skeleton's bind).
    pub fn apply_rules(&self, s: &Skeleton, pose: &[Mat4], w: &mut [f32]) {
        let tid = |n: &str| self.names.iter().position(|x| x == n);
        let p = |j: usize| [pose[j][12], pose[j][13], pose[j][14]];
        let local_rot = |m: &dyn Fn(usize) -> Mat4, j: usize| -> [Point3; 3] {
            let l = match s.bones[j].parent {
                Some(par) => mat4_mul(&mat4_inverse(&m(par as usize)).unwrap(), &m(j)),
                None => m(j),
            };
            rot3(&l)
        };
        let posed = |j: usize| pose[j];
        let bind = |j: usize| s.bones[j].bind;
        for r in &self.rules {
            let bones: Vec<Option<usize>> = r["bones"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|b| find(s, b.as_str().unwrap_or("")))
                        .collect()
                })
                .unwrap_or_default();
            if bones.iter().any(|b| b.is_none()) {
                continue;
            }
            let b: Vec<usize> = bones.into_iter().flatten().collect();
            let f = |k: &str| r[k].as_f64().unwrap_or(0.0) as f32;
            let ramp = |a: f32| {
                ((a - f("from")) / (f("to") - f("from")))
                    .clamp(0.0, 1.0)
                    .powf(f("power"))
            };
            let set = |w: &mut [f32], name: &str, x: f32| {
                if let Some(i) = tid(name) {
                    w[i] = x;
                }
            };
            match r["curve"].as_str().unwrap_or("") {
                "hinge" if b.len() >= 3 => {
                    let (v1, v2) = (
                        normalize(sub(p(b[1]), p(b[0]))),
                        normalize(sub(p(b[2]), p(b[1]))),
                    );
                    let a = dot(v1, v2).clamp(-1.0, 1.0).acos().to_degrees();
                    set(w, r["target"].as_str().unwrap_or(""), ramp(a));
                }
                "flex" if b.len() >= 3 => {
                    let d = inv_rot(&rot3(&pose[b[0]]), sub(p(b[2]), p(b[1])));
                    let q = quat4(&r["frame_rest"]);
                    let d = quat_rotate(q, d);
                    let a = d[2].atan2(-d[1]).to_degrees();
                    set(w, r["target"].as_str().unwrap_or(""), ramp(a));
                }
                "shoulder_grid" if b.len() >= 3 => {
                    let d = normalize(inv_rot(&rot3(&pose[b[0]]), sub(p(b[2]), p(b[1]))));
                    let d = quat_rotate(quat4(&r["chest_rest"]), d);
                    let lift = (-d[1]).clamp(-1.0, 1.0).acos().to_degrees();
                    let heading = d[2].atan2(d[0] * f("sign")).to_degrees();
                    let (l0, ls, hs) = (
                        f("lift0") * f("lift_step"),
                        f("lift_step"),
                        f("heading_step"),
                    );
                    let nh = r["headings"].as_u64().unwrap_or(25) as usize;
                    let targets: Vec<&str> = r["targets"]
                        .as_array()
                        .map(|a| a.iter().filter_map(|x| x.as_str()).collect())
                        .unwrap_or_default();
                    let grids: Vec<&str> = r["grids"]
                        .as_array()
                        .map(|a| a.iter().filter_map(|x| x.as_str()).collect())
                        .unwrap_or_default();
                    for (t, g) in targets.iter().zip(&grids) {
                        let g = g.as_bytes();
                        let rows = g.len() / nh;
                        let x = if lift < l0 || rows == 0 {
                            0.0
                        } else {
                            let rf = ((lift - l0) / ls).clamp(0.0, (rows - 1) as f32);
                            let cf = ((heading + 180.0) / hs).clamp(0.0, (nh - 1) as f32);
                            let (r0, c0) = (rf.floor() as usize, cf.floor() as usize);
                            let (r1, c1) = ((r0 + 1).min(rows - 1), (c0 + 1).min(nh - 1));
                            let (fr, fc) = (rf - r0 as f32, cf - c0 as f32);
                            let at = |r: usize, c: usize| b64(g[r * nh + c]);
                            (1.0 - fr) * ((1.0 - fc) * at(r0, c0) + fc * at(r0, c1))
                                + fr * ((1.0 - fc) * at(r1, c0) + fc * at(r1, c1))
                        };
                        set(w, t, x);
                    }
                }
                curve @ ("knuckle_curl" | "fist_curl") => {
                    let sum: f32 = b
                        .iter()
                        .map(|&j| rot_angle(&local_rot(&bind, j), &local_rot(&posed, j)))
                        .sum();
                    let c = sum / f("full").max(1e-6);
                    let x = if curve == "knuckle_curl" {
                        c * smoothstep((c - 0.2) / 0.2)
                    } else {
                        smoothstep((c - 0.9) / 0.07)
                    };
                    set(w, r["target"].as_str().unwrap_or(""), x);
                }
                _ => {}
            }
        }
    }

    /// `rest + Σ wᵢ Δᵢ`.
    pub fn morph(&self, rest: &[Point3], w: &[f32]) -> Vec<Point3> {
        let mut out = rest.to_vec();
        for (t, d) in self.deltas.iter().enumerate() {
            let k = w.get(t).copied().unwrap_or(0.0);
            if k == 0.0 {
                continue;
            }
            for &(v, dv) in d {
                let o = &mut out[v as usize];
                for c in 0..3 {
                    o[c] += k * dv[c];
                }
            }
        }
        out
    }

    /// Clip weights + rules, morphed positions at frame `k` of 9 (as the
    /// evals sample clips).
    pub fn morphed_at(
        &self,
        g: &Glb,
        clip: &str,
        k: usize,
        s: &Skeleton,
        pose: &[Mat4],
        rest: &[Point3],
    ) -> Vec<Point3> {
        let names = g.animation_names();
        let mut w = vec![0f32; self.names.len()];
        if let Some(ai) = names.iter().position(|n| n == clip) {
            let dur = g.duration(ai).unwrap_or(0.0);
            w = self.clip_weights(g, ai, dur * k as f32 / 8.0);
        }
        self.apply_rules(s, pose, &mut w);
        self.morph(rest, &w)
    }

    /// Runtime rules only (a synthetic pose with no clip), morphed.
    pub fn rules_only(&self, s: &Skeleton, pose: &[Mat4], rest: &[Point3]) -> Vec<Point3> {
        let mut w = vec![0f32; self.names.len()];
        self.apply_rules(s, pose, &mut w);
        self.morph(rest, &w)
    }

    /// Largest |delta| (diagnostics).
    pub fn max_delta(&self, t: usize) -> f32 {
        self.deltas[t]
            .iter()
            .map(|(_, d)| length(*d))
            .fold(0.0, f32::max)
    }
}

fn quat4(v: &Value) -> [f32; 4] {
    let a = v.as_array();
    let g = |i: usize| {
        a.and_then(|a| a.get(i))
            .and_then(|x| x.as_f64())
            .unwrap_or(0.0) as f32
    };
    let q = [g(0), g(1), g(2), g(3)];
    let l = (q.iter().map(|x| x * x).sum::<f32>()).sqrt();
    if l > 0.0 {
        q.map(|x| x / l)
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

/// A (possibly sparse) VEC3 accessor as (glTF vertex, value) pairs.
fn sparse_vec3(g: &Glb, ai: usize) -> Option<Vec<(u32, Point3)>> {
    let a = &g.json["accessors"][ai];
    let mut out: Vec<(u32, Point3)> = Vec::new();
    if a.get("bufferView").is_some() {
        let (_, v) = g.accessor(ai)?;
        for (i, c) in v.chunks(3).enumerate() {
            if c.iter().any(|&x| x != 0.0) {
                out.push((i as u32, [c[0], c[1], c[2]]));
            }
        }
    }
    let Some(sp) = a.get("sparse") else {
        return Some(out);
    };
    let n = sp["count"].as_u64()? as usize;
    let bv = |v: &Value| -> Option<usize> {
        let b = &g.json["bufferViews"][v["bufferView"].as_u64()? as usize];
        Some(
            b["byteOffset"].as_u64().unwrap_or(0) as usize
                + v["byteOffset"].as_u64().unwrap_or(0) as usize,
        )
    };
    let io = bv(&sp["indices"])?;
    let ict = sp["indices"]["componentType"].as_u64()?;
    let vo = bv(&sp["values"])?;
    let ct = a["componentType"].as_u64()?;
    let norm = a["normalized"].as_bool().unwrap_or(false);
    let rd = |o: usize, ct: u64| -> Option<f32> {
        Some(match ct {
            5126 => f32::from_le_bytes(g.bin.get(o..o + 4)?.try_into().ok()?),
            5122 => {
                let x = i16::from_le_bytes(g.bin.get(o..o + 2)?.try_into().ok()?) as f32;
                if norm {
                    (x / 32767.0).max(-1.0)
                } else {
                    x
                }
            }
            5120 => {
                let x = *g.bin.get(o)? as i8 as f32;
                if norm {
                    (x / 127.0).max(-1.0)
                } else {
                    x
                }
            }
            _ => return None,
        })
    };
    let csz = match ct {
        5126 => 4,
        5122 => 2,
        _ => 1,
    };
    let mut dense: HashMap<u32, Point3> = out.into_iter().collect();
    for e in 0..n {
        let idx = match ict {
            5121 => *g.bin.get(io + e)? as u32,
            5123 => {
                u16::from_le_bytes(g.bin.get(io + 2 * e..io + 2 * e + 2)?.try_into().ok()?) as u32
            }
            _ => u32::from_le_bytes(g.bin.get(io + 4 * e..io + 4 * e + 4)?.try_into().ok()?),
        };
        let v = [0, 1, 2].map(|c| rd(vo + (3 * e + c) * csz, ct).unwrap_or(0.0));
        dense.insert(idx, v);
    }
    let mut out: Vec<(u32, Point3)> = dense.into_iter().collect();
    out.sort_by_key(|x| x.0);
    Some(out)
}
