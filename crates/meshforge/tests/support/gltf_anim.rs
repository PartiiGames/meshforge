//! Minimal glTF animation reader for the evaluation tests: node hierarchy,
//! skins (inverse bind matrices by joint name) and animation sampling, so a
//! clip's key pose can drive LBS. meshforge's importer skips animations.
//! Uncompressed buffers only (hlab's baseline export has no meshopt).
#![allow(dead_code, clippy::type_complexity)]

use meshforge::math::{mat4_from_trs, mat4_mul, Mat4, MAT4_IDENTITY};
use serde_json::Value;
use std::collections::HashMap;

pub struct Glb {
    pub json: Value,
    pub bin: Vec<u8>,
    /// The whole file, for meshopt-compressed views (read through
    /// meshforge's own decoder).
    pub raw: Vec<u8>,
}

impl Glb {
    pub fn parse(bytes: &[u8]) -> Option<Glb> {
        if bytes.len() < 20 || &bytes[0..4] != b"glTF" {
            return None;
        }
        let u32le = |o: usize| u32::from_le_bytes(bytes[o..o + 4].try_into().unwrap()) as usize;
        let jl = u32le(12);
        let json: Value = serde_json::from_slice(&bytes[20..20 + jl]).ok()?;
        let mut bin = Vec::new();
        let o = 20 + jl;
        if o + 8 <= bytes.len() {
            let bl = u32le(o);
            bin = bytes[o + 8..o + 8 + bl].to_vec();
        }
        Some(Glb { json, bin, raw: bytes.to_vec() })
    }

    /// Accessor as f32 rows (`ncomp` per element), normalising integer types.
    pub fn accessor(&self, i: usize) -> Option<(usize, Vec<f32>)> {
        let a = &self.json["accessors"][i];
        #[cfg(feature = "face")]
        {
            let view = &self.json["bufferViews"][a["bufferView"].as_u64().unwrap_or(u64::MAX) as usize];
            if view["extensions"]["EXT_meshopt_compression"].is_object() {
                let (v, nc) = meshforge::io::gltf::read_accessor(&self.raw, i).ok()?;
                return Some((nc, v));
            }
        }
        let count = a["count"].as_u64()? as usize;
        let ncomp = match a["type"].as_str()? {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            "MAT4" => 16,
            _ => return None,
        };
        let ct = a["componentType"].as_u64()?;
        let norm = a["normalized"].as_bool().unwrap_or(false);
        let csize = match ct {
            5120 | 5121 => 1,
            5122 | 5123 => 2,
            5125 | 5126 => 4,
            _ => return None,
        };
        let bv = &self.json["bufferViews"][a["bufferView"].as_u64()? as usize];
        if bv.get("extensions").is_some() || bv["buffer"].as_u64().unwrap_or(0) != 0 {
            return None; // compressed or external: not supported here
        }
        let base = bv["byteOffset"].as_u64().unwrap_or(0) as usize
            + a["byteOffset"].as_u64().unwrap_or(0) as usize;
        let stride = bv["byteStride"]
            .as_u64()
            .map_or(ncomp * csize, |s| s as usize);
        let mut out = Vec::with_capacity(count * ncomp);
        for e in 0..count {
            for c in 0..ncomp {
                let o = base + e * stride + c * csize;
                let b = self.bin.get(o..o + csize)?;
                let x = match ct {
                    5126 => f32::from_le_bytes(b.try_into().unwrap()),
                    5120 => {
                        let v = b[0] as i8 as f32;
                        if norm {
                            (v / 127.0).max(-1.0)
                        } else {
                            v
                        }
                    }
                    5121 => {
                        let v = b[0] as f32;
                        if norm {
                            v / 255.0
                        } else {
                            v
                        }
                    }
                    5122 => {
                        let v = i16::from_le_bytes(b.try_into().unwrap()) as f32;
                        if norm {
                            (v / 32767.0).max(-1.0)
                        } else {
                            v
                        }
                    }
                    5123 => {
                        let v = u16::from_le_bytes(b.try_into().unwrap()) as f32;
                        if norm {
                            v / 65535.0
                        } else {
                            v
                        }
                    }
                    _ => u32::from_le_bytes(b.try_into().unwrap()) as f32,
                };
                out.push(x);
            }
        }
        Some((ncomp, out))
    }

    pub fn node_names(&self) -> Vec<String> {
        self.json["nodes"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|n| n["name"].as_str().unwrap_or("").to_string())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Rest local TRS per node.
    fn rest_trs(&self) -> Vec<([f32; 3], [f32; 4], [f32; 3], Option<Mat4>)> {
        let f = |v: &Value, n: usize, d: &[f32]| -> Vec<f32> {
            v.as_array()
                .map(|a| a.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect())
                .unwrap_or_else(|| d[..n].to_vec())
        };
        self.json["nodes"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|n| {
                        let t = f(&n["translation"], 3, &[0.0; 3]);
                        let r = f(&n["rotation"], 4, &[0.0, 0.0, 0.0, 1.0]);
                        let s = f(&n["scale"], 3, &[1.0; 3]);
                        let m = n["matrix"].as_array().map(|m| {
                            let v: Vec<f32> =
                                m.iter().map(|x| x.as_f64().unwrap() as f32).collect();
                            let mut o = [0f32; 16];
                            o.copy_from_slice(&v);
                            o
                        });
                        (
                            [t[0], t[1], t[2]],
                            [r[0], r[1], r[2], r[3]],
                            [s[0], s[1], s[2]],
                            m,
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn animation_names(&self) -> Vec<String> {
        self.json["animations"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|x| x["name"].as_str().unwrap_or("").to_string())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Duration of animation `ai` (max sampler input), if readable.
    pub fn duration(&self, ai: usize) -> Option<f32> {
        let an = &self.json["animations"][ai];
        let mut d = 0f32;
        for s in an["samplers"].as_array()? {
            let (_, t) = self.accessor(s["input"].as_u64()? as usize)?;
            d = d.max(t.last().copied().unwrap_or(0.0));
        }
        Some(d)
    }

    /// World matrices of every node at time `t` of animation `ai` (`None` = rest).
    pub fn world_at(&self, ai: Option<usize>, t: f32) -> Option<Vec<Mat4>> {
        let mut trs = self.rest_trs();
        if let Some(ai) = ai {
            let an = &self.json["animations"][ai];
            let samplers = an["samplers"].as_array()?;
            for ch in an["channels"].as_array()? {
                let node = ch["target"]["node"].as_u64()? as usize;
                let path = ch["target"]["path"].as_str()?;
                let s = &samplers[ch["sampler"].as_u64()? as usize];
                let (_, times) = self.accessor(s["input"].as_u64()? as usize)?;
                let (nc, vals) = self.accessor(s["output"].as_u64()? as usize)?;
                if times.is_empty() || path == "weights" {
                    continue;
                }
                let step = s["interpolation"].as_str() == Some("STEP");
                let cubic = s["interpolation"].as_str() == Some("CUBICSPLINE");
                let k = times.partition_point(|&x| x <= t).clamp(1, times.len()) - 1;
                let k1 = (k + 1).min(times.len() - 1);
                let a = if k1 == k || step {
                    0.0
                } else {
                    ((t - times[k]) / (times[k1] - times[k])).clamp(0.0, 1.0)
                };
                let get = |i: usize| -> Vec<f32> {
                    let i = if cubic { 3 * i + 1 } else { i };
                    vals[i * nc..(i + 1) * nc].to_vec()
                };
                let (v0, v1) = (get(k), get(k1));
                let mut v: Vec<f32> = v0.iter().zip(&v1).map(|(x, y)| x + a * (y - x)).collect();
                if path == "rotation" {
                    let dot: f32 = v0.iter().zip(&v1).map(|(x, y)| x * y).sum();
                    if dot < 0.0 {
                        v = v0.iter().zip(&v1).map(|(x, y)| x + a * (-y - x)).collect();
                    }
                    let l = v.iter().map(|x| x * x).sum::<f32>().sqrt();
                    v.iter_mut().for_each(|x| *x /= l);
                }
                let e = &mut trs[node];
                match path {
                    "translation" => e.0 = [v[0], v[1], v[2]],
                    "rotation" => e.1 = [v[0], v[1], v[2], v[3]],
                    "scale" => e.2 = [v[0], v[1], v[2]],
                    _ => {}
                }
                e.3 = None;
            }
        }
        let local: Vec<Mat4> = trs
            .iter()
            .map(|e| e.3.unwrap_or_else(|| mat4_from_trs(e.0, e.1, e.2)))
            .collect();
        let n = local.len();
        let mut parent = vec![usize::MAX; n];
        for (i, nd) in self.json["nodes"].as_array()?.iter().enumerate() {
            if let Some(ch) = nd["children"].as_array() {
                for c in ch {
                    parent[c.as_u64()? as usize] = i;
                }
            }
        }
        let mut world: Vec<Option<Mat4>> = vec![None; n];
        fn solve(
            i: usize,
            parent: &[usize],
            local: &[Mat4],
            world: &mut Vec<Option<Mat4>>,
        ) -> Mat4 {
            if let Some(m) = world[i] {
                return m;
            }
            let m = if parent[i] == usize::MAX {
                local[i]
            } else {
                let p = solve(parent[i], parent, local, world);
                mat4_mul(&p, &local[i])
            };
            world[i] = Some(m);
            m
        }
        Some(
            (0..n)
                .map(|i| solve(i, &parent, &local, &mut world))
                .collect(),
        )
    }

    /// Morph weights of animation `ai` at its first key (the `weights`
    /// channel on any node), if it has one.
    pub fn weights_at(&self, ai: usize) -> Option<Vec<f32>> {
        let an = &self.json["animations"][ai];
        let samplers = an["samplers"].as_array()?;
        for ch in an["channels"].as_array()? {
            if ch["target"]["path"].as_str() != Some("weights") {
                continue;
            }
            let s = &samplers[ch["sampler"].as_u64()? as usize];
            let (_, times) = self.accessor(s["input"].as_u64()? as usize)?;
            let (_, vals) = self.accessor(s["output"].as_u64()? as usize)?;
            let n = vals.len() / times.len().max(1);
            let cubic = s["interpolation"].as_str() == Some("CUBICSPLINE");
            let o = if cubic { n / 3 } else { 0 };
            let m = if cubic { n / 3 } else { n };
            return Some(vals[o..o + m].to_vec());
        }
        None
    }

    /// Inverse bind matrix per joint name, from every skin.
    pub fn inverse_binds(&self) -> HashMap<String, Mat4> {
        let names = self.node_names();
        let mut out = HashMap::new();
        for s in self.json["skins"].as_array().into_iter().flatten() {
            let joints: Vec<usize> = s["joints"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_u64().map(|v| v as usize))
                        .collect()
                })
                .unwrap_or_default();
            let ibm = s["inverseBindMatrices"]
                .as_u64()
                .and_then(|i| self.accessor(i as usize));
            for (k, &j) in joints.iter().enumerate() {
                let m = match &ibm {
                    Some((16, v)) => {
                        let mut o = [0f32; 16];
                        o.copy_from_slice(&v[16 * k..16 * k + 16]);
                        o
                    }
                    _ => MAT4_IDENTITY,
                };
                out.insert(names[j].clone(), m);
            }
        }
        out
    }

    /// Skinning matrices (`world · inverse_bind`) by joint name at a pose.
    pub fn skin_by_name(
        &self,
        world: &[Mat4],
        ibm_from: &HashMap<String, Mat4>,
    ) -> HashMap<String, Mat4> {
        let names = self.node_names();
        let mut out = HashMap::new();
        for (i, n) in names.iter().enumerate() {
            if let Some(ibm) = ibm_from.get(n) {
                out.insert(n.clone(), mat4_mul(&world[i], ibm));
            }
        }
        out
    }
}
