//! hlab's cast probe cells, read from hlab's own files (design §20.14).
//!
//! hlab wrote each probe character as the measure saw it
//! (`<body>_tee_<tier>_<weights>.glb`: body and garments (`clothes` at game), the default joint
//! names, one `probe_<pose>` clip per located cell with its corrective
//! weights keyed). This test reproduces hlab's tee fold measure on those
//! files (largest growth of a welded garments edge's dihedral, posed against
//! rest, over the panel: every vertex at |x| < 0.85 of the LeftUpperArm
//! head's |x| and above the Hips head + 0.14·k), so the cells come from
//! hlab's tee rows in both weight sets, not from our body-to-tee port.
//! For each cell it prints hlab's numbers beside ours, the rows at hlab's
//! worst bf7ce02 edge in both weight sets, and the arm, clavicle and spine
//! shares across x at that edge's height (both weight sets).
//!
//! Inputs are hlab data, never committed: `HLAB_BOW_DIR` (the GLBs, `logs/`
//! with each character's scale `k`, and `cells_bf7ce02.tsv`). Skips without
//! it.
#![cfg(all(feature = "gltf", feature = "face"))]
#![allow(clippy::needless_range_loop, clippy::type_complexity)]

#[path = "support/gltf_anim.rs"]
mod gltf_anim;

use gltf_anim::Glb;
use meshforge::math::{cross, dot, length, mat4_mul, sub, Mat4};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

type P3 = [f32; 3];

fn xf(m: &Mat4, p: P3) -> P3 {
    [
        m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12],
        m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13],
        m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14],
    ]
}

/// One weight set's character: the garments primitive and its skin.
struct Char {
    glb: Glb,
    raw: Vec<P3>,
    tris: Vec<[u32; 3]>,
    joints: Vec<[usize; 4]>,
    weights: Vec<[f32; 4]>,
    /// Morph target deltas (dense per target).
    morphs: Vec<Vec<(u32, P3)>>,
    /// Skin joint → node, name, inverse bind.
    nodes: Vec<usize>,
    names: Vec<String>,
    ibm: Vec<Mat4>,
}

impl Char {
    fn load(path: &Path) -> Char {
        Char::load_parts(path, &["garments", "clothes"])
    }

    /// The primitives whose material is one of `want`, merged in file
    /// order (each primitive's triangles and morph deltas offset).
    fn load_parts(path: &Path, want: &[&str]) -> Char {
        let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let glb = Glb::parse(&bytes).expect("glb");
        let mats: Vec<String> = glb.json["materials"].as_array().map(|a| a.iter().map(|m| m["name"].as_str().unwrap_or("").to_string()).collect()).unwrap_or_default();
        let prims = glb.json["meshes"][0]["primitives"].as_array().expect("primitives").clone();
        // `want` entries ending in `*` match a material name prefix
        let hit = |n: &str| want.iter().any(|w| *w == n || (w.ends_with('*') && n.starts_with(&w[..w.len() - 1])));
        let pis: Vec<usize> = (0..prims.len()).filter(|&i| prims[i]["material"].as_u64().and_then(|m| mats.get(m as usize)).is_some_and(|n| hit(n))).collect();
        assert!(!pis.is_empty(), "{}: no primitive with material {want:?}", path.display());
        let (mut raw, mut joints, mut weights, mut tris) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut morphs: Vec<Vec<(u32, P3)>> = Vec::new();
        for pi in pis {
            let prim = meshforge::io::gltf::read_primitive(&bytes, 0, pi).expect("primitive");
            let off = raw.len() as u32;
            let pos = prim.attribute("POSITION").expect("POSITION");
            raw.extend(pos.chunks(3).map(|c| [c[0], c[1], c[2]]));
            let j = prim.attribute("JOINTS_0").expect("JOINTS_0");
            let w = prim.attribute("WEIGHTS_0").expect("WEIGHTS_0");
            joints.extend(j.chunks(4).map(|c| [0, 1, 2, 3].map(|k| c[k] as usize)));
            weights.extend(w.chunks(4).map(|c| {
                let s: f32 = c.iter().sum();
                [0, 1, 2, 3].map(|k| c[k] / s.max(1e-9))
            }));
            tris.extend(prim.indices.chunks(3).map(|c| [c[0] + off, c[1] + off, c[2] + off]));
            for (t, tg) in prim.targets.iter().enumerate() {
                if morphs.len() <= t {
                    morphs.resize(t + 1, Vec::new());
                }
                if let Some(c) = tg.iter().find(|c| c.name == "POSITION") {
                    morphs[t].extend(c.deltas.indices.iter().zip(&c.deltas.values).map(|(&i, &d)| (i + off, d)));
                }
            }
        }
        let skin = &glb.json["skins"][0];
        let nodes: Vec<usize> = skin["joints"].as_array().expect("joints").iter().map(|x| x.as_u64().unwrap() as usize).collect();
        let all = glb.node_names();
        let names: Vec<String> = nodes.iter().map(|&n| all[n].clone()).collect();
        let (_, m) = glb.accessor(skin["inverseBindMatrices"].as_u64().expect("ibm") as usize).expect("ibm accessor");
        let ibm: Vec<Mat4> = m.chunks(16).map(|c| c.try_into().unwrap()).collect();
        Char { glb, raw, tris, joints, weights, morphs, nodes, names, ibm }
    }

    /// Skinned positions at animation `ai` (`None` = rest), its morph
    /// weights applied first.
    fn posed(&self, ai: Option<usize>) -> Vec<P3> {
        self.posed_with(ai, &self.joints, &self.weights)
    }

    /// Skinned positions at `ai` with other rows and no morph targets.
    fn posed_rows_nomorph(&self, ai: Option<usize>, joints: &[[usize; 4]], weights: &[[f32; 4]]) -> Vec<P3> {
        let world = self.glb.world_at(ai, 0.0).expect("world_at");
        let sk: Vec<Mat4> = (0..self.nodes.len()).map(|j| mat4_mul(&world[self.nodes[j]], &self.ibm[j])).collect();
        (0..self.raw.len())
            .map(|v| {
                let mut o = [0.0f32; 3];
                for q in 0..4 {
                    let w = weights[v][q];
                    if w > 0.0 {
                        let p = xf(&sk[joints[v][q]], self.raw[v]);
                        for c in 0..3 {
                            o[c] += w * p[c];
                        }
                    }
                }
                o
            })
            .collect()
    }

    /// [`Char::posed`] with other rows.
    fn posed_with(&self, ai: Option<usize>, joints: &[[usize; 4]], weights: &[[f32; 4]]) -> Vec<P3> {
        let world = self.glb.world_at(ai, 0.0).expect("world_at");
        let sk: Vec<Mat4> = (0..self.nodes.len()).map(|j| mat4_mul(&world[self.nodes[j]], &self.ibm[j])).collect();
        let mut src = self.raw.clone();
        if let Some(ai) = ai {
            if let Some(kw) = self.glb.weights_at(ai) {
                for (t, &k) in kw.iter().enumerate() {
                    if k > 0.0 {
                        for &(i, d) in self.morphs.get(t).into_iter().flatten() {
                            let p = &mut src[i as usize];
                            for c in 0..3 {
                                p[c] += k * d[c];
                            }
                        }
                    }
                }
            }
        }
        (0..src.len())
            .map(|v| {
                let mut o = [0.0f32; 3];
                for q in 0..4 {
                    let w = weights[v][q];
                    if w > 0.0 {
                        let p = xf(&sk[joints[v][q]], src[v]);
                        for c in 0..3 {
                            o[c] += w * p[c];
                        }
                    }
                }
                o
            })
            .collect()
    }

    fn joint_pos(&self, name: &str) -> P3 {
        let world = self.glb.world_at(None, 0.0).unwrap();
        let j = self.names.iter().position(|n| n == name).unwrap_or_else(|| panic!("no joint {name}"));
        let m = world[self.nodes[j]];
        [m[12], m[13], m[14]]
    }

    fn row(&self, v: usize) -> Vec<(String, f32)> {
        let mut r: Vec<(String, f32)> = (0..4).filter(|&q| self.weights[v][q] > 0.0).map(|q| (short(&self.names[self.joints[v][q]]), self.weights[v][q])).collect();
        r.sort_by(|a, b| b.1.total_cmp(&a.1));
        r
    }
}

fn short(n: &str) -> String {
    n.rsplit(':').next().unwrap_or(n).to_string()
}

/// Joint groups for the shares: the arm (upper arm and below, twist
/// included), the clavicle, the spine joints by name, the neck and head.
fn group(n: &str) -> &'static str {
    let n = short(n);
    if n.contains("UpperArm") || n.contains("ArmTwist") || n.contains("LowerArm") || n.contains("ForeArm") || n.contains("Hand") {
        "arm"
    } else if n.ends_with("Shoulder") {
        "clav"
    } else if n == "Chest" {
        "Chest"
    } else if n == "UpperChest" {
        "UpperChest"
    } else if n == "Spine2" {
        "Spine2"
    } else if n == "Spine1" || n == "Spine" || n == "Hips" {
        "lower"
    } else if n.starts_with("Neck") || n == "Head" {
        "neck"
    } else {
        "other"
    }
}
const GROUPS: [&str; 8] = ["arm", "clav", "Chest", "UpperChest", "Spine2", "lower", "neck", "other"];

fn shares(c: &Char, v: usize) -> [f32; 8] {
    let mut s = [0.0; 8];
    for q in 0..4 {
        let g = group(&c.names[c.joints[v][q]]);
        s[GROUPS.iter().position(|x| *x == g).unwrap()] += c.weights[v][q];
    }
    s
}

fn unit_n(p: &[P3], t: [u32; 3]) -> Option<P3> {
    let [a, b, c] = t.map(|i| p[i as usize]);
    let n = cross(sub(b, a), sub(c, a));
    let l = length(n);
    (l > 1e-12).then(|| n.map(|x| x / l))
}

/// hlab's measure: (fold, edge ends, rest centre) over the panel.
fn fold(rest: &[P3], posed: &[P3], tris: &[[u32; 3]], panel: &dyn Fn(P3) -> bool) -> (f32, (u32, u32), P3, usize) {
    let key = |p: P3| p.map(|x| (x * 1e5).round() as i32);
    let mut weld: HashMap<[i32; 3], u32> = HashMap::new();
    let id: Vec<u32> = rest.iter().map(|&p| { let n = weld.len() as u32; *weld.entry(key(p)).or_insert(n) }).collect();
    let mut edges: HashMap<(u32, u32), (Vec<usize>, (u32, u32))> = HashMap::new();
    for (f, t) in tris.iter().enumerate() {
        for q in 0..3 {
            let (a, b) = (t[q], t[(q + 1) % 3]);
            let (x, y) = (id[a as usize], id[b as usize]);
            if x != y {
                let e = edges.entry((x.min(y), x.max(y))).or_insert((Vec::new(), (a, b)));
                e.0.push(f);
            }
        }
    }
    let inp: Vec<bool> = tris.iter().map(|t| t.iter().all(|&v| panel(rest[v as usize]))).collect();
    let ang = |x: P3, y: P3| dot(x, y).clamp(-1.0, 1.0).acos().to_degrees();
    let mut best = (f32::MIN, (0, 0), [0.0; 3], 0usize);
    let mut over45 = 0;
    for (fs, ends) in edges.values() {
        if fs.len() != 2 || !inp[fs[0]] || !inp[fs[1]] {
            continue;
        }
        let (Some(a0), Some(b0), Some(a1), Some(b1)) = (unit_n(rest, tris[fs[0]]), unit_n(rest, tris[fs[1]]), unit_n(posed, tris[fs[0]]), unit_n(posed, tris[fs[1]])) else { continue };
        let g = ang(a1, b1) - ang(a0, b0);
        over45 += (g > 45.0) as usize;
        if g > best.0 {
            let (i, j) = *ends;
            let m = [0, 1, 2].map(|c| (rest[i as usize][c] + rest[j as usize][c]) / 2.0);
            best = (g, *ends, m, 0);
        }
    }
    best.3 = over45;
    best
}

fn cm(p: P3) -> String {
    format!("[{:.1},{:.1},{:.1}]", p[0] * 100.0, p[1] * 100.0, p[2] * 100.0)
}

fn fmt_row(r: &[(String, f32)]) -> String {
    r.iter().map(|(n, w)| format!("{n} {w:.2}")).collect::<Vec<_>>().join(", ")
}

#[test]
fn hlab_bow_cells() {
    let Some(dir) = std::env::var_os("HLAB_BOW_DIR").map(PathBuf::from) else {
        eprintln!("hlab_bow_cells: HLAB_BOW_DIR unset; skipped");
        return;
    };
    let tsv = std::fs::read_to_string(dir.join("cells_bf7ce02.tsv")).expect("cells_bf7ce02.tsv");
    let mut lines = tsv.lines();
    let head: Vec<&str> = lines.next().unwrap().split('\t').collect();
    let col = |n: &str| head.iter().position(|h| *h == n || h.starts_with(&format!("{n} "))).unwrap_or_else(|| panic!("column {n}"));
    let only = std::env::var("HLAB_BOW_ONLY").ok();
    let mut cache: HashMap<String, Char> = HashMap::new();
    let mut missing = Vec::new();
    let mut checked = 0;
    let mut off = Vec::new();
    for l in lines {
        let f: Vec<&str> = l.split('\t').collect();
        let (body, tier, pose) = (f[col("body")], f[col("tier")], f[col("pose")]);
        if only.as_ref().is_some_and(|o| !o.split(',').any(|x| x == body)) {
            continue;
        }
        let (hmh, hbf): (f32, f32) = (f[col("makehuman_deg")].parse().unwrap(), f[col("bf7ce02_deg")].parse().unwrap());
        let files = [format!("{body}_tee_{tier}_makehuman.glb"), format!("{body}_tee_{tier}_bf7ce02.glb")];
        if files.iter().any(|x| !dir.join(x).exists()) {
            missing.push(format!("{body} {tier} {pose}"));
            continue;
        }
        for x in &files {
            if !cache.contains_key(x) {
                cache.insert(x.clone(), Char::load(&dir.join(x)));
            }
        }
        let (mh, bf) = (&cache[&files[0]], &cache[&files[1]]);
        // hlab's k for this character, from its log
        let log = std::fs::read_to_string(dir.join("logs").join(format!("{body}_{tier}_bf7ce02.txt"))).unwrap_or_default();
        let k: f32 = log.lines().find_map(|l| l.strip_prefix("MB body scale k ").and_then(|r| r.split(';').next()).and_then(|x| x.trim().parse().ok())).unwrap_or_else(|| panic!("{body} {tier}: no k in the log"));
        let rest = bf.posed(None);
        let rest_mh = mh.posed(None);
        // MakeHuman's vertex for each bf7ce02 vertex: the same index when the
        // files agree, else the nearest by rest position (the game tier's
        // clothes differ by a few vertices between the weight sets)
        let same = mh.raw.len() == bf.raw.len();
        let mv: Vec<usize> = if same {
            (0..rest.len()).collect()
        } else {
            (0..rest.len()).map(|v| (0..rest_mh.len()).min_by(|&a, &b| length(sub(rest_mh[a], rest[v])).total_cmp(&length(sub(rest_mh[b], rest[v])))).unwrap()).collect()
        };
        let gap = (0..rest.len()).map(|v| length(sub(rest[v], rest_mh[mv[v]]))).fold(0.0f32, f32::max);
        let waist = bf.joint_pos("Hips")[1] + 0.08 * k;
        let arm_x = bf.joint_pos("LeftUpperArm")[0].abs();
        let panel = move |p: P3| p[0].abs() < 0.85 * arm_x && p[1] > waist + 0.06 * k;
        let clip = format!("probe_{}", pose.replace(' ', "_"));
        let ai = bf.glb.animation_names().iter().position(|n| *n == clip);
        let Some(ai) = ai else {
            missing.push(format!("{body} {tier} {pose} (no clip {clip})"));
            continue;
        };
        let ai_mh = mh.glb.animation_names().iter().position(|n| *n == clip).expect("the same clip in the MakeHuman file");
        let (pb, pm) = (bf.posed(Some(ai)), mh.posed(Some(ai_mh)));
        let (fb, eb, cb, nb) = fold(&rest, &pb, &bf.tris, &panel);
        let (fm, _, cmh, nm) = fold(&rest_mh, &pm, &mh.tris, &panel);
        checked += 1;
        let he = f[col("bf7ce02_edge")];
        eprintln!("== {body} | {tier} | {pose}: hlab MH {hmh:.1} bf7ce02 {hbf:.1} | ours MH {fm:.1} ({nm} > 45) bf7ce02 {fb:.1} ({nb} > 45) | panel |x| < {:.2} cm, y > {:.2} cm, k {k} | rest gap between the files {:.2} mm{}", 85.0 * arm_x, (waist + 0.06 * k) * 100.0, gap * 1000.0, if same { "" } else { " (vertex counts differ: matched by position)" });
        eprintln!("   worst edge ours v{}-v{} at {} (hlab {he} at {}); MakeHuman's at {}", eb.0, eb.1, cm(cb), f[col("bf7ce02_edge_rest_centre_cm")], cm(cmh));
        if (fb - hbf).abs() > 3.0 || (fm - hmh).abs() > 3.0 {
            off.push(format!("{body} {tier} {pose}: ours {fm:.1}/{fb:.1} vs hlab {hmh:.1}/{hbf:.1}"));
        }
        // hlab's worst-edge triangles' vertices: rows in both sets
        let mut vs: Vec<usize> = Vec::new();
        for c in [col("bf7ce02_tri1"), col("bf7ce02_tri2")] {
            for part in f[c].split(" ; ") {
                if let Some(v) = part.trim().strip_prefix('v').and_then(|r| r.split_whitespace().next()).and_then(|x| x.parse().ok()) {
                    if !vs.contains(&v) {
                        vs.push(v);
                    }
                }
            }
        }
        for &v in &vs {
            eprintln!("   v{v} {} moved bf {} mh {} | bf7ce02 {} || MakeHuman {}", cm(rest[v]), cm(sub(pb[v], rest[v])), cm(sub(pm[mv[v]], rest_mh[mv[v]])), fmt_row(&bf.row(v)), fmt_row(&mh.row(mv[v])));
        }
        // shares across x at the edge's height, on its side (x sign and
        // front/back): 2 cm bins of |x|
        let c0 = vs.iter().fold([0.0f32; 3], |s, &v| [0, 1, 2].map(|q| s[q] + rest[v][q] / vs.len() as f32));
        let front = c0[2] > bf.joint_pos("Chest")[2];
        let sx = c0[0].signum();
        let mut bins: Vec<([f32; 8], [f32; 8], usize)> = vec![([0.0; 8], [0.0; 8], 0); 12];
        for v in 0..rest.len() {
            let p = rest[v];
            if (p[1] - c0[1]).abs() > 0.015 || p[0] * sx < -0.005 || ((p[2] > bf.joint_pos("Chest")[2]) != front) {
                continue;
            }
            let b = ((p[0].abs() * 100.0) / 2.0) as usize;
            if b >= bins.len() {
                continue;
            }
            let (sb, sm) = (shares(bf, v), shares(mh, mv[v]));
            let e = &mut bins[b];
            for g in 0..8 {
                e.0[g] += sb[g];
                e.1[g] += sm[g];
            }
            e.2 += 1;
        }
        eprintln!("   across |x| at y {:.1} cm, {} ({}): arm / clav / Chest / UpperChest / Spine2, bf7ce02 | MakeHuman", c0[1] * 100.0, if front { "front" } else { "back" }, if sx < 0.0 { "right" } else { "left" });
        for (b, e) in bins.iter().enumerate() {
            if e.2 == 0 {
                continue;
            }
            let n = e.2 as f32;
            let f5 = |s: &[f32; 8]| format!("{:.2} {:.2} {:.2} {:.2} {:.2}", s[0] / n, s[1] / n, s[2] / n, s[3] / n, s[4] / n);
            eprintln!("     |x| {:>2}-{:<2} cm (n {:>3}): {} | {}", 2 * b, 2 * b + 2, e.2, f5(&e.0), f5(&e.1));
        }
    }
    eprintln!("== {checked} cells measured; no files for: {}", if missing.is_empty() { "-".into() } else { missing.join("; ") });
    eprintln!("== cells where our measure differs from hlab's by more than 3 deg: {}", if off.is_empty() { "none".into() } else { off.join("; ") });
    assert!(checked > 0, "no cell measured");
}

/// meshforge's garment transfer against hlab's (design §21): for each of
/// hlab's 26 located cells, the MakeHuman file's body rows (the `skin`
/// primitives) are transferred onto its clothes (the garments primitive,
/// rest mesh) with `transfer_weights_with` and the settings `auto_weights`
/// uses for garment shells, then the tee fold is measured on the cell's
/// probe clip beside hlab's own clothes rows (hlab's copy-and-smooth
/// transfer from the same body rows). Also the mean row gap between the two
/// over the panel. `HLAB_BOW_DIR` as for [`hlab_bow_cells`].
#[test]
fn hlab_garment_transfer() {
    let Some(dir) = std::env::var_os("HLAB_BOW_DIR").map(PathBuf::from) else {
        eprintln!("hlab_garment_transfer: HLAB_BOW_DIR unset; skipped");
        return;
    };
    let tsv = std::fs::read_to_string(dir.join("cells_bf7ce02.tsv")).expect("cells_bf7ce02.tsv");
    let mut lines = tsv.lines();
    let head: Vec<&str> = lines.next().unwrap().split('\t').collect();
    let col = |n: &str| head.iter().position(|h| *h == n).unwrap_or_else(|| panic!("column {n}"));
    let topts = meshforge::weights::AutoWeightsOptions::default().transfer;
    let mut cache: HashMap<String, (Char, Vec<P3>, Vec<[usize; 4]>, Vec<[f32; 4]>, f32)> = HashMap::new();
    // the transfer's source per file (rest positions, rows in the file's joints)
    let mut sources: HashMap<String, (Vec<P3>, Vec<meshforge::weights::Influences4>)> = HashMap::new();
    let (mut n, mut worse_h, mut worse_m) = (0, 0, 0);
    let mut rows_out = Vec::new();
    for l in lines {
        let f: Vec<&str> = l.split('\t').collect();
        let (body, tier, pose) = (f[col("body")], f[col("tier")], f[col("pose")]);
        let file = format!("{body}_tee_{tier}_makehuman.glb");
        if !dir.join(&file).exists() {
            continue;
        }
        if !cache.contains_key(&file) {
            let cl = Char::load(&dir.join(&file));
            let rest = cl.posed(None);
            // the source: the uncut body (`HLAB_BODY_DIR/<body>.glb`, hlab's
            // body_full with MakeHuman's rows; joints mapped by name) when
            // given, else the file's own skin (cut under the clothes)
            let (srest, sidx, srows, src_name) = match std::env::var_os("HLAB_BODY_DIR").map(|d| PathBuf::from(d).join(format!("{body}.glb"))).filter(|p| p.exists()) {
                Some(bp) => {
                    let (scene, _) = meshforge::io::gltf::import_with(&std::fs::read(&bp).unwrap(), &meshforge::io::gltf::ImportOptions::default(), None).expect("body");
                    let o = scene.objects.iter().find(|o| o.mesh.skin_weights().is_some()).expect("skinned body");
                    let bsk = &scene.skeletons[o.skeleton.unwrap()];
                    let m = &o.mesh;
                    let (bj, bw) = m.skin_weights().unwrap().to_fixed4();
                    let mut idx = Vec::new();
                    for fc in m.faces() {
                        let vs: Vec<u32> = m.face_vertices(fc).map(|v| v.index() as u32).collect();
                        for t in 1..vs.len() - 1 {
                            idx.extend_from_slice(&[vs[0], vs[t], vs[t + 1]]);
                        }
                    }
                    // body joint -> this file's skin joint, by hlab's naming
                    let hl = |n: &str| -> String {
                        match n {
                            "Spine1" => "hl_spine04".into(),
                            "Spine2" => "Spine1".into(),
                            "Chest" => "hl_spine02".into(),
                            "UpperChest" => "Spine2".into(),
                            "Neck1" => "hl_neck02".into(),
                            "Neck2" => "hl_neck03".into(),
                            x => x.replace("UpperArm", "Arm").replace("LowerArm", "ForeArm").replace("UpperLeg", "UpLeg").replace("LowerLeg", "Leg"),
                        }
                    };
                    let map: Vec<u16> = bsk
                        .bones
                        .iter()
                        .map(|b| {
                            let bn = short(&b.name);
                            // hlab's name mapped to the body's first; the
                            // same name only when no hlab name maps to it
                            // (`Spine1` is a different joint in each)
                            cl.names.iter().position(|n| hl(&short(n)) == bn).unwrap_or(0) as u16
                        })
                        .collect();
                    if cache.is_empty() {
                        let show: Vec<String> = bsk.bones.iter().enumerate().filter(|(_, b)| ["Spine", "Spine1", "Spine2", "hl_spine02", "hl_spine04", "Neck", "hl_neck02", "LeftShoulder", "LeftArm", "LeftArmTwist", "LeftForeArm"].contains(&short(&b.name).as_str())).map(|(i, b)| format!("{} -> {}", short(&b.name), short(&cl.names[map[i] as usize]))).collect();
                        eprintln!("   joint map (body -> file): {}", show.join(", "));
                    }
                    let unmapped: Vec<&str> = bsk.bones.iter().enumerate().filter(|(i, b)| map[*i] == 0 && short(&b.name) != short(&cl.names[0])).map(|(_, b)| b.name.as_str()).collect();
                    let rows: Vec<meshforge::weights::Influences4> = bj.iter().zip(&bw).map(|(j, w)| (j.map(|x| map[x as usize]), *w)).collect();
                    let used: std::collections::BTreeSet<&str> = bj.iter().zip(&bw).flat_map(|(j, w)| (0..4).filter(|&q| w[q] > 0.0).map(|q| bsk.bones[j[q] as usize].name.as_str()).collect::<Vec<_>>()).filter(|n| unmapped.contains(n)).collect();
                    if !used.is_empty() {
                        eprintln!("   {body}: body joints with weight but no match in the file: {used:?}");
                    }
                    // the skin part only (the fused base layer follows it)
                    let bytes = std::fs::read(&bp).unwrap();
                    let g = Glb::parse(&bytes).unwrap();
                    let ns = g.json["scenes"][0]["extras"]["hlab_baseline"]["skin_and_base_layer"][0]["vertices"].as_u64().map_or(m.positions().len(), |x| x as usize);
                    let idx: Vec<u32> = idx.chunks(3).filter(|t| t.iter().all(|&v| (v as usize) < ns)).flatten().copied().collect();
                    (m.positions()[..ns].to_vec(), idx, rows[..ns].to_vec(), "uncut body_full (skin part)")
                }
                None => {
                    let sk = Char::load_parts(&dir.join(&file), &["skin"]);
                    let srest = sk.posed(None);
                    let sidx: Vec<u32> = sk.tris.iter().flatten().copied().collect();
                    let srows: Vec<meshforge::weights::Influences4> = (0..srest.len()).map(|v| (sk.joints[v].map(|j| j as u16), sk.weights[v])).collect();
                    (srest, sidx, srows, "the file's cut skin")
                }
            };
            // how far the clothes sit from the source (frames must agree)
            let far = rest.iter().filter(|p| srest.iter().map(|q| length(sub(**p, *q))).fold(f32::MAX, f32::min) > 0.03).count();
            eprintln!("   {file}: source {src_name}, {} verts; clothes vertices more than 3 cm from it: {far} of {}", srest.len(), rest.len());
            let didx: Vec<u32> = cl.tris.iter().flatten().copied().collect();
            let t0 = std::time::Instant::now();
            let out = meshforge::weights::transfer_weights_with(
                &meshforge::weights::SkinnedMeshRef { mesh: meshforge::weights::TriMeshRef::new(&srest, &sidx), weights: &srows },
                &meshforge::weights::TriMeshRef::new(&rest, &didx),
                &topts,
            )
            .expect("transfer");
            let ms = t0.elapsed().as_secs_f32() * 1000.0;
            let j: Vec<[usize; 4]> = out.weights.iter().map(|r| r.0.map(|x| x as usize)).collect();
            let w: Vec<[f32; 4]> = out.weights.iter().map(|r| r.1).collect();
            eprintln!("== {file}: body {} verts / {} tris -> clothes {} verts / {} tris in {ms:.0} ms", srest.len(), sidx.len() / 3, rest.len(), cl.tris.len());
            // where ours differs from hlab's rows: mean |ours - hlab| per joint
            // group over the panel's vertices, by region (|x| / the upper arm
            // joint's |x| inner < 0.6 <= side; front or back of the Chest joint)
            {
                let arm_x = cl.joint_pos("LeftUpperArm")[0].abs();
                let cz = cl.joint_pos("Chest")[2];
                let k_log = std::fs::read_to_string(dir.join("logs").join(format!("{body}_{tier}_makehuman.txt"))).unwrap_or_default();
                let k: f32 = k_log.lines().find_map(|l| l.strip_prefix("MB body scale k ").and_then(|r| r.split(';').next()).and_then(|x| x.trim().parse().ok())).unwrap_or(1.0);
                let floor = cl.joint_pos("Hips")[1] + 0.14 * k;
                let mut acc: HashMap<(&str, &str), ([f32; 8], usize)> = HashMap::new();
                for v in 0..rest.len() {
                    let pv = rest[v];
                    if pv[0].abs() >= 0.85 * arm_x || pv[1] <= floor {
                        continue;
                    }
                    let reg = if pv[0].abs() / arm_x < 0.6 { "inner" } else { "side" };
                    let fb = if pv[2] > cz { "front" } else { "back" };
                    let mut d = [0.0f32; 8];
                    for q in 0..4 {
                        let gi = |n: &str| GROUPS.iter().position(|x| *x == group(n)).unwrap();
                        d[gi(&cl.names[cl.joints[v][q]])] += cl.weights[v][q];
                        d[gi(&cl.names[j[v][q]])] -= w[v][q];
                    }
                    let e = acc.entry((reg, fb)).or_insert(([0.0; 8], 0));
                    for g in 0..8 {
                        e.0[g] += d[g];
                    }
                    e.1 += 1;
                }
                let mut keys: Vec<_> = acc.keys().copied().collect();
                keys.sort();
                for kk in keys {
                    let (d, c) = acc[&kk];
                    eprintln!("   {file} {} {} ({c} v): hlab - ours, mean per group: {}", kk.0, kk.1, GROUPS.iter().zip(d).map(|(g, x)| format!("{g} {:+.3}", x / c as f32)).collect::<Vec<_>>().join(" "));
                }
            }
            sources.insert(file.clone(), (srest.clone(), srows.clone()));
            cache.insert(file.clone(), (cl, rest, j, w, ms));
        }
        let (cl, rest, oj, ow, _) = &cache[&file];
        let log = std::fs::read_to_string(dir.join("logs").join(format!("{body}_{tier}_makehuman.txt"))).unwrap_or_default();
        let k: f32 = log.lines().find_map(|l| l.strip_prefix("MB body scale k ").and_then(|r| r.split(';').next()).and_then(|x| x.trim().parse().ok())).unwrap_or_else(|| panic!("{body} {tier}: no k"));
        let waist = cl.joint_pos("Hips")[1] + 0.08 * k;
        let arm_x = cl.joint_pos("LeftUpperArm")[0].abs();
        let panel = move |p: P3| p[0].abs() < 0.85 * arm_x && p[1] > waist + 0.06 * k;
        let clip = format!("probe_{}", pose.replace(' ', "_"));
        let Some(ai) = cl.glb.animation_names().iter().position(|x| *x == clip) else { continue };
        let ph = cl.posed(Some(ai));
        let pm = cl.posed_with(Some(ai), oj, ow);
        let (fh, _, ch, _) = fold(rest, &ph, &cl.tris, &panel);
        let (fm, em, cmf, _) = fold(rest, &pm, &cl.tris, &panel);
        // our worst edge: both triangles' vertices, ours against hlab's rows,
        // and the nearest body vertex (the transfer's source) with its row
        {
            let (srest, srows) = &sources[&file];
            let key = |p: P3| p.map(|x| (x * 1e5).round() as i32);
            let (ka, kb) = (key(rest[em.0 as usize]), key(rest[em.1 as usize]));
            let mut vs: Vec<usize> = Vec::new();
            for t in &cl.tris {
                let ks: Vec<[i32; 3]> = t.iter().map(|&v| key(rest[v as usize])).collect();
                if ks.contains(&ka) && ks.contains(&kb) {
                    for &v in t {
                        if !vs.contains(&(v as usize)) {
                            vs.push(v as usize);
                        }
                    }
                }
            }
            let names = |r: &[(usize, f32)]| -> String {
                let mut r = r.to_vec();
                r.retain(|x| x.1 > 0.0);
                r.sort_by(|a, b| b.1.total_cmp(&a.1));
                r.iter().map(|(j, w)| format!("{} {w:.2}", short(&cl.names[*j]))).collect::<Vec<_>>().join(", ")
            };
            eprintln!("   ours worst edge {body} {tier} {pose} ({fm:.1}):");
            for v in vs {
                let (si, sd) = (0..srest.len()).map(|i| (i, length(sub(srest[i], rest[v])))).min_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
                let sr: Vec<(usize, f32)> = (0..4).map(|q| (srows[si].0[q] as usize, srows[si].1[q])).collect();
                let hr: Vec<(usize, f32)> = (0..4).map(|q| (cl.joints[v][q], cl.weights[v][q])).collect();
                let or: Vec<(usize, f32)> = (0..4).map(|q| (oj[v][q], ow[v][q])).collect();
                eprintln!("      v{v} {} | ours {} | hlab {} | nearest body {} ({:.1} cm): {}", cm(rest[v]), names(&or), names(&hr), cm(srest[si]), sd * 100.0, names(&sr));
            }
        }
        // mean row gap (half L1 over joints) on the panel's vertices
        let mut gap = 0.0f32;
        let mut cnt = 0;
        for v in 0..rest.len() {
            if !panel(rest[v]) {
                continue;
            }
            let mut m: HashMap<usize, f32> = HashMap::new();
            for q in 0..4 {
                *m.entry(cl.joints[v][q]).or_default() += cl.weights[v][q];
                *m.entry(oj[v][q]).or_default() -= ow[v][q];
            }
            gap += 0.5 * m.values().map(|x| x.abs()).sum::<f32>();
            cnt += 1;
        }
        let hlab_mh: f32 = f[col("makehuman_deg")].parse().unwrap();
        n += 1;
        worse_m += (fm > fh + 10.0) as usize;
        worse_h += (fh > fm + 10.0) as usize;
        rows_out.push(format!("{body} | {tier} | {pose} | hlab's rows {fh:.1} (hlab measured {hlab_mh:.1}) at {} | ours {fm:.1} at {} | row gap {:.3}", cm(ch), cm(cmf), gap / cnt.max(1) as f32));
    }
    eprintln!("== garment transfer: hlab's clothes rows (MakeHuman body) against meshforge transfer_weights from the same body rows");
    for r in &rows_out {
        eprintln!("   {r}");
    }
    eprintln!("== {n} cells; ours more than 10 deg worse than hlab's rows: {worse_m}; hlab's more than 10 deg worse than ours: {worse_h}");
    assert!(n > 0, "no cell measured");
}

// ------------------------------------------------------------ §21 step 1

/// A hash grid of triangles for segment tests (hlab's `Grid::hit`).
struct TriGrid {
    cell: f32,
    map: HashMap<[i32; 3], Vec<u32>>,
}

impl TriGrid {
    fn new(p: &[P3], tris: &[[u32; 3]], cell: f32) -> TriGrid {
        let mut map: HashMap<[i32; 3], Vec<u32>> = HashMap::new();
        for (i, t) in tris.iter().enumerate() {
            let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
            for &v in t {
                for c in 0..3 {
                    lo[c] = lo[c].min(p[v as usize][c]);
                    hi[c] = hi[c].max(p[v as usize][c]);
                }
            }
            let a = lo.map(|x| (x / cell).floor() as i32);
            let b = hi.map(|x| (x / cell).floor() as i32);
            for x in a[0]..=b[0] {
                for y in a[1]..=b[1] {
                    for z in a[2]..=b[2] {
                        map.entry([x, y, z]).or_default().push(i as u32);
                    }
                }
            }
        }
        TriGrid { cell, map }
    }

    /// Whether the segment `o + h·d`, `from < h <= to` (`d` unit), crosses a
    /// triangle.
    fn hit(&self, p: &[P3], tris: &[[u32; 3]], o: P3, d: P3, from: f32, to: f32) -> bool {
        let n = (((to - from) / (0.5 * self.cell)).ceil() as usize).max(1);
        let mut seen: Vec<u32> = Vec::new();
        for s in 0..=n {
            let h = from + (to - from) * s as f32 / n as f32;
            let q = [0, 1, 2].map(|c| ((o[c] + h * d[c]) / self.cell).floor() as i32);
            for dx in -1..=1 {
                for dy in -1..=1 {
                    for dz in -1..=1 {
                        let Some(list) = self.map.get(&[q[0] + dx, q[1] + dy, q[2] + dz]) else { continue };
                        for &t in list {
                            if seen.contains(&t) {
                                continue;
                            }
                            seen.push(t);
                            let [a, b, c] = tris[t as usize].map(|v| p[v as usize]);
                            // Möller–Trumbore
                            let (e1, e2) = (sub(b, a), sub(c, a));
                            let pv = cross(d, e2);
                            let det = dot(e1, pv);
                            if det.abs() < 1e-12 {
                                continue;
                            }
                            let tv = sub(o, a);
                            let u = dot(tv, pv) / det;
                            if !(0.0..=1.0).contains(&u) {
                                continue;
                            }
                            let qv = cross(tv, e1);
                            let v = dot(d, qv) / det;
                            if v < 0.0 || u + v > 1.0 {
                                continue;
                            }
                            let hh = dot(e2, qv) / det;
                            if hh > from && hh <= to {
                                return true;
                            }
                        }
                    }
                }
            }
        }
        false
    }
}

fn normalize3(v: P3) -> Option<P3> {
    let l = length(v);
    (l > 1e-12).then(|| v.map(|x| x / l))
}

/// The fair table (design §21 step 1): hlab's garment kit (`HLAB_GK_DIR`,
/// `glb/<body>/<top>/<hero|game>.glb`), every probe clip, hlab's top rows
/// against meshforge's untuned `transfer_weights_with` (preset
/// `TransferOptions::for_garments`) from the file's MakeHuman skin rows onto
/// the uncut top. Scored like for like without the top's correctives (they
/// are built from hlab's final weights; hlab's as shipped, with them, is
/// printed beside), the body skinned with its keyed correctives as hlab does:
/// - the chest fold (hero_tee's measure, on the uncut top);
/// - skin-out (`stray`, `stray_arm`, hero_tee's measure with the uncut top
///   as both "should be" and "is" covered, every skin triangle: the kit's
///   bodies carry the whole skin, so the culled triangles count too).
///
/// Neck-through needs the cut top and is not scored. `HLAB_GK_BODIES`
/// (comma list) limits the bodies.
#[test]
fn hlab_garment_table() {
    let Some(dir) = std::env::var_os("HLAB_GK_DIR").map(PathBuf::from) else {
        eprintln!("hlab_garment_table: HLAB_GK_DIR unset; skipped");
        return;
    };
    let only = std::env::var("HLAB_GK_BODIES").ok();
    let mut bodies: Vec<String> = std::fs::read_dir(dir.join("glb")).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| !n.starts_with("._")).collect();
    bodies.sort();
    let mut n_files = 0;
    for body in bodies.iter().filter(|b| only.as_ref().is_none_or(|o| o.split(',').any(|x| x == b.as_str()))) {
        for top in ["tee-crew", "sweatshirt-crew", "hoodie-pullover", "jacket-bomber"] {
            for tier in ["hero", "game"] {
                let path = dir.join("glb").join(body).join(top).join(format!("{tier}.glb"));
                if !path.exists() {
                    continue;
                }
                n_files += 1;
                garment_file(body, top, tier, &path);
            }
        }
    }
    assert!(n_files > 0, "no kit file");
}

fn garment_file(body: &str, top: &str, tier: &str, path: &Path) {
    let bytes = std::fs::read(path).unwrap();
    let topc = Char::load_parts(path, &["mh_*"]);
    let skin_all = Char::load_parts(path, &["skin"]);
    let ex = &topc.glb.json["scenes"][0]["extras"]["hlab_modelii_garments"];
    let parts = ex["body_primitive"].as_array().expect("body_primitive");
    let sp = parts.iter().find(|p| p["part"] == "skin").expect("skin part");
    let (nsv, nst) = (sp["vertices"].as_u64().unwrap() as usize, sp["triangles"].as_u64().unwrap() as usize);
    let height = ex["spec"]["body"]["height_m"].as_f64().unwrap_or(1.75) as f32;
    let k = height / 1.75;
    // rest
    let trest = topc.posed(None);
    let srest_all = skin_all.posed(None);
    let srest: Vec<P3> = srest_all[..nsv].to_vec();
    let stris: Vec<[u32; 3]> = skin_all.tris[..nst].to_vec();
    // meshforge's skeleton and the skin joint -> bone map
    let (scene, _) = meshforge::io::gltf::import_with(&bytes, &meshforge::io::gltf::ImportOptions::default(), None).expect("import");
    let o = scene.objects.iter().find(|o| o.mesh.skin_weights().is_some()).unwrap();
    let skel = scene.skeletons[o.skeleton.unwrap()].clone();
    let bone_of: Vec<u16> = topc.names.iter().map(|n| skel.bones.iter().position(|b| b.name == *n).unwrap_or_else(|| panic!("joint {n}")) as u16).collect();
    let back: HashMap<u16, usize> = bone_of.iter().enumerate().map(|(j, &b)| (b, j)).collect();
    // ours: the untuned transfer from the MakeHuman skin rows
    let srows: Vec<meshforge::weights::Influences4> = (0..nsv).map(|v| (skin_all.joints[v].map(|j| bone_of[j]), skin_all.weights[v])).collect();
    let sidx: Vec<u32> = stris.iter().flatten().copied().collect();
    let tidx: Vec<u32> = topc.tris.iter().flatten().copied().collect();
    // the variants (`HLAB_GK_VARIANTS`, default `base`): base = the preset;
    // v1 = + collar rule; v2 / v3 = + garment smoothing 4 / 8 rounds; v4a /
    // v4b = v1 + v2 / v3 (design §21.3)
    let variants: Vec<String> = std::env::var("HLAB_GK_VARIANTS").unwrap_or_else(|_| "base".into()).split(',').map(|x| x.trim().to_string()).collect();
    let mut ours: Vec<(String, Vec<[usize; 4]>, Vec<[f32; 4]>, f32)> = Vec::new();
    for var in &variants {
        let mut topts = meshforge::weights::TransferOptions::for_garments(&skel);
        // w1 = collar band from the neck opening + 8 rounds, both scaled by
        // the edge length; w2 = w1 + arm rows held near the skin; w3 = w2 +
        // sleeves and armpits (design §21.4)
        let (sm, nc, band, hold, sleeve) = match var.as_str() {
            "v1" => (0, true, false, false, false),
            "v2" => (4, false, false, false, false),
            "v3" => (8, false, false, false, false),
            "v4a" => (4, true, false, false, false),
            "v4b" => (8, true, false, false, false),
            "w1" => (8, true, true, false, false),
            "w2" => (8, true, true, true, false),
            "w3" => (8, true, true, true, true),
            "w5" | "w5a" | "w6" | "w7" | "w8" | "w9" | "w10" | "w10f" => (8, true, true, true, false),
            _ => (0, false, false, false, false),
        };
        // w5 = w2 + the collar rules v5 and the standoff band; w5a without
        // the standoff (design §21.6)
        topts.collar_v5 = var == "w5" || var == "w5a";
        topts.collar_standoff = var == "w5";
        // w6 = w2 + the collar band cut to a sphere at the neck; w7 = w6 + the
        // glue toward the skin's trunk share (design §21.7)
        topts.collar_sphere = var == "w6" || var == "w7";
        topts.glue_trunk = var == "w7";
        // w8 = w6 with the joints above the neck dropped and the row
        // renormalised (design §21.9)
        topts.collar_sphere |= var == "w8";
        topts.neck_drop = var == "w8";
        // w9 = w6 with the collar's neck share capped at the skin's (design §21.12)
        topts.collar_sphere |= var == "w9";
        topts.collar_skin_cap = var == "w9";
        // w10 / w10f = w6 with the above-neck share folded into the neck's parent,
        // everywhere / in front of the neck only (design §21.14)
        topts.collar_sphere |= var == "w10" || var == "w10f";
        topts.neck_fold_parent = match var.as_str() { "w10" => 1, "w10f" => 2, _ => 0 };
        topts.garment_smoothing = sm;
        topts.neck_collar = nc;
        topts.garment_band = band;
        topts.hold_arm_rows = hold;
        topts.sleeve_rule = sleeve;
        // HLAB_GK_TRACE=body/top:u,u,...;... (design §21.13): those vertices
        // and their 1-ring traced through every step, game tier only
        let traced: Vec<u32> = if tier == "game" {
            std::env::var("HLAB_GK_TRACE").ok().and_then(|t| t.split(';').find_map(|c| c.strip_prefix(&format!("{body}/{top}:")).map(|l| l.split(',').filter_map(|x| x.trim().parse::<u32>().ok()).collect::<Vec<u32>>()))).map(|seed| {
                let mut all: Vec<u32> = seed.clone();
                for t in &topc.tris {
                    if t.iter().any(|v| seed.contains(v)) {
                        all.extend(t.iter().copied());
                    }
                }
                all.sort_unstable();
                all.dedup();
                all
            }).unwrap_or_default()
        } else {
            Vec::new()
        };
        topts.trace_vertices = traced.clone();
        let t0 = std::time::Instant::now();
        let (out, tstats) = meshforge::weights::transfer_weights_detailed(
            &meshforge::weights::SkinnedMeshRef { mesh: meshforge::weights::TriMeshRef::new(&srest, &sidx), weights: &srows },
            &meshforge::weights::TriMeshRef::new(&trest, &tidx),
            &topts,
        )
        .expect("transfer");
        let ms = t0.elapsed().as_secs_f32() * 1e3;
        if !traced.is_empty() {
            let bname = |b: u16| back.get(&b).map_or(format!("b{b}"), |&j| short(&topc.names[j]));
            let fmt = |r: &[(u16, f32)]| r.iter().filter(|x| x.1 > 0.005).map(|(b, w)| format!("{} {w:.3}", bname(*b))).collect::<Vec<_>>().join(", ");
            for &u in &traced {
                let p = trest[u as usize];
                let (si, sd) = (0..nsv).map(|s| (s, length(sub(srest[s], p)))).min_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
                let hrow: Vec<(u16, f32)> = (0..4).filter(|&q| topc.weights[u as usize][q] > 0.0).map(|q| (bone_of[topc.joints[u as usize][q]], topc.weights[u as usize][q])).collect();
                let srow: Vec<(u16, f32)> = (0..4).filter(|&q| skin_all.weights[si][q] > 0.0).map(|q| (bone_of[skin_all.joints[si][q]], skin_all.weights[si][q])).collect();
                eprintln!("TRACE {body}/{top} {var} u{u} at {} | hlab {} | nearest skin vertex {:.1} mm: {}", cm(p), fmt(&hrow), sd * 1000.0, fmt(&srow));
                for t in tstats.trace.iter().filter(|t| t.vertex == u) {
                    eprintln!("TRACE {body}/{top} {var} u{u}   {:<52} {:>8.4} | {}", t.step, t.value, fmt(&t.row));
                }
                let fr: Vec<(u16, f32)> = (0..4).filter(|&q| out.weights[u as usize].1[q] > 0.0).map(|q| (out.weights[u as usize].0[q], out.weights[u as usize].1[q])).collect();
                eprintln!("TRACE {body}/{top} {var} u{u}   {:<52} {:>8} | {}", "final (4 influences)", "", fmt(&fr));
            }
        }
        let oj: Vec<[usize; 4]> = out.weights.iter().map(|r| r.0.map(|b| *back.get(&b).unwrap_or(&0))).collect();
        let ow: Vec<[f32; 4]> = out.weights.iter().map(|r| r.1).collect();
        ours.push((var.clone(), oj, ow, ms));
    }
    // joint sets: descendants of Head and the hands (skip), of the upper arms (arm)
    let nodes_children: Vec<Vec<usize>> = topc.glb.json["nodes"].as_array().unwrap().iter().map(|n| n["children"].as_array().map(|a| a.iter().map(|x| x.as_u64().unwrap() as usize).collect()).unwrap_or_default()).collect();
    let all_names = topc.glb.node_names();
    let under = |roots: &[&str]| -> Vec<bool> {
        let mut mark = vec![false; all_names.len()];
        let mut stack: Vec<usize> = (0..all_names.len()).filter(|&i| roots.contains(&short(&all_names[i]).as_str())).collect();
        while let Some(i) = stack.pop() {
            if !mark[i] {
                mark[i] = true;
                stack.extend(nodes_children[i].iter().copied());
            }
        }
        topc.nodes.iter().map(|&nd| mark[nd]).collect()
    };
    let head_hands = under(&["Head", "LeftHand", "RightHand"]);
    let upper_arms = under(&["LeftArm", "RightArm"]);
    let share = |c: &Char, v: usize, m: &[bool]| -> f32 { (0..4).filter(|&q| m[c.joints[v][q]]).map(|q| c.weights[v][q]).sum() };
    let hips_y = topc.joint_pos("mixamorig:Hips")[1];
    let arm_x = topc.joint_pos("mixamorig:LeftArm")[0].abs();
    let waist = hips_y + 0.08 * k;
    let panel = move |p: P3| p[0].abs() < 0.85 * arm_x && p[1] > waist + 0.06 * k;
    // skin-out: the body triangles looked at and their samples meant to be
    // covered (the uncut top at rest within (-0.03k, 0.06k] along the rest normal)
    let rest_grid = TriGrid::new(&trest, &topc.tris, 0.03 * k);
    const BARY: [(f32, f32); 7] = [(0.6, 0.2), (0.2, 0.6), (0.2, 0.2), (1.0 / 3.0, 1.0 / 3.0), (0.5, 0.0), (0.0, 0.5), (0.5, 0.5)];
    let mut covered: Vec<(usize, Vec<(f32, f32)>, bool)> = Vec::new();
    for (ti, t) in stris.iter().enumerate() {
        let c = t.map(|v| srest[v as usize]);
        if c.iter().any(|p| p[1] < waist) || t.iter().any(|&v| share(&skin_all, v as usize, &head_hands) > 0.5) {
            continue;
        }
        let Some(nu0) = normalize3(cross(sub(c[1], c[0]), sub(c[2], c[0]))) else { continue };
        let samples: Vec<(f32, f32)> = BARY
            .iter()
            .copied()
            .filter(|&(u, v)| {
                let p0 = [0, 1, 2].map(|q| c[0][q] + u * (c[1][q] - c[0][q]) + v * (c[2][q] - c[0][q]));
                rest_grid.hit(&trest, &topc.tris, p0, nu0, -0.03 * k, 0.06 * k)
            })
            .collect();
        if !samples.is_empty() {
            let arm = t.iter().map(|&v| share(&skin_all, v as usize, &upper_arms)).sum::<f32>() / 3.0 > 0.5;
            covered.push((ti, samples, arm));
        }
    }
    let names: Vec<String> = topc.glb.animation_names();
    // HLAB_GK_CUT=<cut kit dir> (design §21.6): neck-through at game and
    // phone on hlab's cut tops (`cut_<tier>.glb`, with its map to this
    // uncut top), hero_tee's measure: skin vertices drawn at the tier
    // within 0.14·k of the neck joint, whose posed normal ray hits the
    // uncut top within 2 cm but not the cut top within 3 mm. Ours carries
    // our uncut rows through hlab's map (hlab re-cuts with our weights, so
    // its own numbers are the reference). Both tops without their
    // correctives, the body with its own.
    if tier == "game" {
        if let Some(cdir) = std::env::var_os("HLAB_GK_CUT") {
            for ct in ["game", "phone"] {
                let cp = PathBuf::from(&cdir).join("glb").join(body).join(top).join(format!("cut_{ct}.glb"));
                if !cp.exists() {
                    continue;
                }
                let cut = Char::load_parts(&cp, &["mh_*"]);
                let cbody = Char::load_parts(&cp, &["skin"]);
                let cex = &cut.glb.json["scenes"][0]["extras"]["hlab_modelii_garments_cut"];
                let map: Vec<usize> = cex["cut_to_uncut"].as_array().expect("cut_to_uncut").iter().map(|x| x.as_u64().unwrap() as usize).collect();
                assert_eq!(map.len(), cut.raw.len(), "{body} {top} {ct}: map length");
                let sp = cex["body_primitive"].as_array().unwrap().iter().find(|p| p["part"] == "skin").expect("skin part").clone();
                let nst_c = sp["triangles"].as_u64().unwrap() as usize;
                let kc = cex["spec"]["body"]["height_m"].as_f64().unwrap_or(1.75) as f32 / 1.75;
                // the kit file's joints -> the cut file's, by name
                let to_cut: Vec<usize> = topc.names.iter().map(|n| cut.names.iter().position(|m| m == n).unwrap_or(0)).collect();
                let crest_b = cbody.posed(None);
                let neck = cut.joint_pos("mixamorig:Neck");
                let mut used = vec![false; crest_b.len()];
                for t in &cbody.tris[..nst_c] {
                    for &v in t {
                        used[v as usize] = true;
                    }
                }
                let zone: Vec<usize> = (0..crest_b.len()).filter(|&v| used[v] && length(sub(crest_b[v], neck)) < 0.14 * kc).collect();
                let cnames = cut.glb.animation_names();
                // HLAB_GK_RECUT=<dir> with HLAB_GK_RECUT_SETS=label=set:rows,...
                // (design §21.10): the same measures on another cut of this
                // top, `<dir>/<set>/<body>/<top>/cut_<ct>.json` ({cut_to_uncut,
                // tris}: hlab's real cut maps, triangles rebuilt by a private
                // harness), the rows `hlab` (the kit's) or one of our variants.
                // The cut's rest is the uncut top's, pushed out along its normals
                // by hlab's stand-off (1 mm game, 3 mm phone; hlab's tucks, a few
                // mm on a few vertices, are not reproduced).
                let mut recuts: Vec<(String, String, Char, Vec<P3>, Vec<usize>)> = Vec::new();
                if let (Some(rdir), Ok(sets)) = (std::env::var_os("HLAB_GK_RECUT"), std::env::var("HLAB_GK_RECUT_SETS")) {
                    let mut vn = vec![[0.0f32; 3]; topc.raw.len()];
                    for t in &topc.tris {
                        let n = cross(sub(topc.raw[t[1] as usize], topc.raw[t[0] as usize]), sub(topc.raw[t[2] as usize], topc.raw[t[0] as usize]));
                        for &v in t {
                            for c in 0..3 {
                                vn[v as usize][c] += n[c];
                            }
                        }
                    }
                    for spec in sets.split(',') {
                        let (label, rest) = spec.split_once('=').expect("label=set:rows");
                        let (set, rows) = rest.split_once(':').expect("set:rows");
                        let rp = PathBuf::from(&rdir).join(set).join(body).join(top).join(format!("cut_{ct}.json"));
                        let rj: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&rp).unwrap_or_else(|e| panic!("{}: {e}", rp.display()))).expect("recut json");
                        let rmap: Vec<usize> = rj["cut_to_uncut"].as_array().unwrap().iter().map(|x| x.as_u64().unwrap() as usize).collect();
                        let rtris: Vec<[u32; 3]> = rj["tris"].as_array().unwrap().iter().map(|t| [0, 1, 2].map(|q| t[q].as_u64().unwrap() as u32)).collect();
                        let (sj, sw): (&[[usize; 4]], &[[f32; 4]]) = if rows == "hlab" {
                            (&topc.joints, &topc.weights)
                        } else {
                            let o = ours.iter().find(|o| o.0 == rows).unwrap_or_else(|| panic!("recut rows {rows}: not a variant in this run"));
                            (&o.1, &o.2)
                        };
                        let mut cv = Char::load_parts(&cp, &["mh_*"]);
                        // hlab's shipped cut rest where it kept the same vertex (its
                        // stand-off and tucks), else the uncut top pushed out
                        let shipped: HashMap<usize, usize> = map.iter().enumerate().map(|(i, &u)| (u, i)).collect();
                        cv.raw = rmap.iter().map(|&u| {
                            if let Some(&i) = shipped.get(&u) {
                                return cut.raw[i];
                            }
                            let n = normalize3(vn[u]).unwrap_or([0.0; 3]);
                            // hlab's stand-off for the top: 1 mm at game, 3 mm at phone
                            let push = if ct == "phone" { 0.003 } else { 0.001 };
                            [0, 1, 2].map(|c| topc.raw[u][c] + push * n[c])
                        }).collect();
                        cv.tris = rtris;
                        cv.joints = rmap.iter().map(|&u| sj[u].map(|j| to_cut[j])).collect();
                        cv.weights = rmap.iter().map(|&u| sw[u]).collect();
                        for m in cv.morphs.iter_mut() {
                            m.clear();
                        }
                        let crest_v = cv.posed(None);
                        recuts.push((format!("{label}@{set}"), rows.to_string(), cv, crest_v, rmap));
                    }
                }
                for (ai, clip) in cnames.iter().enumerate() {
                    let Some(pose) = clip.strip_prefix("probe_") else { continue };
                    let Some(ki) = names.iter().position(|n| n == clip) else { continue };
                    let pb = cbody.posed(Some(ai));
                    // posed vertex normals of the drawn skin
                    let mut nb = vec![[0.0f32; 3]; pb.len()];
                    for t in &cbody.tris[..nst_c] {
                        let n = cross(sub(pb[t[1] as usize], pb[t[0] as usize]), sub(pb[t[2] as usize], pb[t[0] as usize]));
                        for &v in t {
                            for c in 0..3 {
                                nb[v as usize][c] += n[c];
                            }
                        }
                    }
                    let count = |pw: &[P3], pc: &[P3]| -> usize {
                        let gw = TriGrid::new(pw, &topc.tris, 0.02);
                        let gc = TriGrid::new(pc, &cut.tris, 0.02);
                        zone.iter()
                            .filter(|&&v| {
                                let Some(n) = normalize3(nb[v]) else { return false };
                                gw.hit(pw, &topc.tris, pb[v], n, 0.0, 0.02) && !gc.hit(pc, &cut.tris, pb[v], n, 0.0, 0.003)
                            })
                            .count()
                    };
                    let hw = topc.posed_rows_nomorph(Some(ki), &topc.joints, &topc.weights);
                    let hc = cut.posed_rows_nomorph(Some(ai), &cut.joints, &cut.weights);
                    let nh = count(&hw, &hc);
                    // the chest fold on the cut top (hero_tee measures the cut)
                    let crest = cut.posed(None);
                    let fh_cut = fold(&crest, &hc, &cut.tris, &panel);
                    let shd = |pc: &[P3]| if SHOULDER_POSES.contains(&pose) { shoulder_folds(&crest, pc, &cut.tris, &cut, kc) } else { 0 };
                    let sh_h = shd(&hc);
                    for (label, rows, cv, crest_v, rmap) in &recuts {
                        let pw = match ours.iter().find(|o| o.0 == *rows) {
                            Some(o) => topc.posed_rows_nomorph(Some(ki), &o.1, &o.2),
                            None => hw.clone(),
                        };
                        let pc = cv.posed_rows_nomorph(Some(ai), &cv.joints, &cv.weights);
                        let gw = TriGrid::new(&pw, &topc.tris, 0.02);
                        let gc = TriGrid::new(&pc, &cv.tris, 0.02);
                        let neck_r = zone
                            .iter()
                            .filter(|&&v| {
                                let Some(n) = normalize3(nb[v]) else { return false };
                                gw.hit(&pw, &topc.tris, pb[v], n, 0.0, 0.02) && !gc.hit(&pc, &cv.tris, pb[v], n, 0.0, 0.003)
                            })
                            .count();
                        let fr = fold(crest_v, &pc, &cv.tris, &panel);
                        let shr = if SHOULDER_POSES.contains(&pose) { shoulder_folds(crest_v, &pc, &cv.tris, cv, kc) } else { 0 };
                        let want = format!("{body}/{top}/{ct}/{pose}");
                        // HLAB_GK_NECKDIAG (design §21.15): the skin vertices this cut's
                        // neck-through counts, each with the gap to the cut top along its
                        // ray (the first of 3..30 mm that hits), and the uncut collar
                        // vertices this cut keeps (within 0.16 k of the neck joint)
                        if std::env::var("HLAB_GK_NECKDIAG").is_ok_and(|d| d.split(';').any(|x| x == want)) {
                            for &v in &zone {
                                let Some(n) = normalize3(nb[v]) else { continue };
                                if !(gw.hit(&pw, &topc.tris, pb[v], n, 0.0, 0.02) && !gc.hit(&pc, &cv.tris, pb[v], n, 0.0, 0.003)) {
                                    continue;
                                }
                                let gap = [0.004f32, 0.005, 0.006, 0.008, 0.010, 0.015, 0.020, 0.030].into_iter().find(|&t| gc.hit(&pc, &cv.tris, pb[v], n, 0.0, t)).map_or("none <= 30 mm".to_string(), |t| format!("<= {:.0} mm", t * 1000.0));
                                eprintln!("NECKDIAG {want} {label} counted s{v} at {} (to the neck {:.1} cm) gap {gap}", cm(crest_b[v]), length(sub(crest_b[v], neck)) * 100.0);
                            }
                            let kept: Vec<usize> = rmap.iter().copied().filter(|&u| length(sub(trest[u], neck)) < 0.16 * kc).collect();
                            eprintln!("NECKDIAG {want} {label} kept collar {} : {}", kept.len(), kept.iter().map(|u| u.to_string()).collect::<Vec<_>>().join(","));
                        }
                        if std::env::var("HLAB_GK_EDGES").is_ok_and(|d| d.split(';').any(|x| x == want)) {
                            let (uj, uw): (&[[usize; 4]], &[[f32; 4]]) = match ours.iter().find(|o| o.0 == *rows) {
                                Some(o) => (&o.1, &o.2),
                                None => (&topc.joints, &topc.weights),
                            };
                            let sk = (&skin_all, &srest_all[..nsv]);
                            let necks = [cut.joint_pos("mixamorig:Neck"), cut.joint_pos("mixamorig:LeftArm"), cut.joint_pos("mixamorig:RightArm")];
                            if let Ok(rib) = std::env::var("HLAB_GK_RIB") {
                                for u in rib.split(',').filter_map(|x| x.trim().parse::<usize>().ok()).filter(|&u| u < topc.raw.len()) {
                                    let row = |j: &[usize; 4], w: &[f32; 4]| -> String {
                                        let mut r: Vec<(usize, f32)> = (0..4).map(|q| (j[q], w[q])).filter(|x| x.1 > 0.0).collect();
                                        r.sort_by(|a, b| b.1.total_cmp(&a.1));
                                        r.iter().map(|(j, w)| format!("{} {w:.2}", short(&topc.names[*j]))).collect::<Vec<_>>().join(", ")
                                    };
                                    let p = trest[u];
                                    let (si, sd) = (0..nsv).map(|s| (s, length(sub(srest_all[s], p)))).min_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
                                    let srow: Vec<(usize, f32)> = (0..4).map(|q| (skin_all.joints[si][q], skin_all.weights[si][q])).filter(|x| x.1 > 0.0).collect();
                                    eprintln!("RIB {want} {label} u{u} {} kept {} | rows {} | hlab {} | skin {:.1} cm: {}", cm(p), rmap.contains(&u), row(&uj[u], &uw[u]), row(&topc.joints[u], &topc.weights[u]), sd * 100.0, srow.iter().map(|(j, w)| format!("{} {w:.2}", short(&skin_all.names[*j]))).collect::<Vec<_>>().join(", "));
                                }
                            }
                            edge_dump(&format!("{want} {label}"), &EdgeCut { rest: crest_v, posed: &pc, tris: &cv.tris, map: rmap }, &EdgeTop { c: &topc, rest: &trest, posed: &pw, rows: (uj, uw), hlab_posed: &hw }, sk, &panel, necks, kc);
                        }
                        println!("GR\t{body}\t{top}\t{ct}\t{pose}\t{label}\t{neck_r}\t{:.1}\t{shr}\t{nh}\t{:.1}\t{sh_h}", fr.0, fh_cut.0);
                    }
                    for (var, oj, ow, _) in &ours {
                        let pw = topc.posed_rows_nomorph(Some(ki), oj, ow);
                        let cj: Vec<[usize; 4]> = map.iter().map(|&u| oj[u].map(|j| to_cut[j])).collect();
                        let cw: Vec<[f32; 4]> = map.iter().map(|&u| ow[u]).collect();
                        let pc = cut.posed_rows_nomorph(Some(ai), &cj, &cw);
                        let fo_cut = fold(&crest, &pc, &cut.tris, &panel);
                        println!("GN\t{body}\t{top}\t{ct}\t{pose}\t{nh}\t{}\t{var}\t{}\t{:.1}\t{:.1}\t{sh_h}\t{}", count(&pw, &pc), zone.len(), fh_cut.0, fo_cut.0, shd(&pc));
                        let want = format!("{body}/{top}/{ct}-cut/{pose}");
                        if std::env::var("HLAB_GK_DUMP").is_ok_and(|d| d.split(';').any(|x| x == want)) {
                            for (lab, f, rows_j, rows_w, posed) in [("ours", &fo_cut, &cj, &cw, &pc), ("hlab", &fh_cut, &cut.joints, &cut.weights, &hc)] {
                                let at = f.2;
                                eprintln!("DUMP {want} {var} {lab}: fold {:.1} at [{:.1},{:.1},{:.1}]", f.0, at[0] * 100.0, at[1] * 100.0, at[2] * 100.0);
                                let (a, b2) = f.1;
                                let key = |p: P3| p.map(|x| (x * 1e5).round() as i32);
                                let (ka, kb) = (key(crest[a as usize]), key(crest[b2 as usize]));
                                let mut vs: Vec<usize> = Vec::new();
                                for t in &cut.tris {
                                    let ks: Vec<[i32; 3]> = t.iter().map(|&v| key(crest[v as usize])).collect();
                                    if ks.contains(&ka) && ks.contains(&kb) {
                                        vs.extend(t.iter().map(|&v| v as usize).filter(|v| !vs.contains(v)).collect::<Vec<_>>());
                                    }
                                }
                                for v in vs {
                                    let row = |j: &[usize; 4], w: &[f32; 4]| -> String {
                                        let mut r: Vec<(usize, f32)> = (0..4).map(|q| (j[q], w[q])).filter(|x| x.1 > 0.0).collect();
                                        r.sort_by(|a, b| b.1.total_cmp(&a.1));
                                        r.iter().map(|(j, w)| format!("{} {w:.2}", short(&cut.names[*j]))).collect::<Vec<_>>().join(", ")
                                    };
                                    eprintln!("DUMP   v{v} {} moved {} | ours {} | hlab {}", cm(crest[v]), cm(sub(posed[v], crest[v])), row(&cj[v], &cw[v]), row(&cut.joints[v], &cut.weights[v]));
                                    let _ = (rows_j, rows_w);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let mut lines = Vec::new();
    for (ai, clip) in names.iter().enumerate() {
        let Some(pose) = clip.strip_prefix("probe_") else { continue };
        let pb_all = skin_all.posed(Some(ai));
        // the top three ways: hlab's rows with the top's correctives (as
        // shipped), hlab's rows without, ours without
        let ph = topc.posed(Some(ai));
        let ph0 = topc.posed_rows_nomorph(Some(ai), &topc.joints, &topc.weights);
        let f = |pt: &[P3]| fold(&trest, pt, &topc.tris, &panel).0;
        let (fh, fh0) = (f(&ph), f(&ph0));
        let skin_out = |pt: &[P3]| -> (f32, f32) {
            let grid = TriGrid::new(pt, &topc.tris, 0.03 * k);
            let (mut s, mut sa) = (0.0f32, 0.0f32);
            for (ti, samples, arm) in &covered {
                let t = stris[*ti];
                let c = t.map(|v| pb_all[v as usize]);
                let n = cross(sub(c[1], c[0]), sub(c[2], c[0]));
                let area = length(n) / 2.0;
                let Some(nu) = normalize3(n) else { continue };
                let out = samples
                    .iter()
                    .filter(|&&(u, v)| {
                        let p = [0, 1, 2].map(|q| c[0][q] + u * (c[1][q] - c[0][q]) + v * (c[2][q] - c[0][q]));
                        !grid.hit(pt, &topc.tris, p, nu, 0.0, 0.06 * k)
                    })
                    .count();
                let a = area * out as f32 / 7.0;
                if *arm {
                    sa += a;
                } else {
                    s += a;
                }
            }
            (s / (k * k) * 1e4, sa / (k * k) * 1e4)
        };
        let (sh0, sha0) = skin_out(&ph0);
        for (var, oj, ow, _) in &ours {
            let po0 = topc.posed_rows_nomorph(Some(ai), oj, ow);
            let (fo0, edge, at, _) = fold(&trest, &po0, &topc.tris, &panel);
            let (so0, soa0) = skin_out(&po0);
            // the worst edge's rest centre (cm), for the triage by region
            lines.push(format!("GK\t{body}\t{top}\t{tier}\t{pose}\t{fh:.1}\t{fh0:.1}\t{fo0:.1}\t{sh0:.2}\t{sha0:.2}\t{so0:.2}\t{soa0:.2}\t{var}\t{:.1},{:.1},{:.1}", at[0] * 100.0, at[1] * 100.0, at[2] * 100.0));
            // sh.top on the uncut top (the hero tier ships it uncut)
            if SHOULDER_POSES.contains(&pose) {
                lines.push(format!("GS\t{body}\t{top}\t{tier}\t{pose}\t{}\t{}\t{var}", shoulder_folds(&trest, &ph0, &topc.tris, &topc, k), shoulder_folds(&trest, &po0, &topc.tris, &topc, k)));
            }
            // HLAB_GK_DUMP="body/top/tier/pose;…": the worst edge's rows,
            // ours against hlab's, and the nearest skin vertex's
            let want = format!("{body}/{top}/{tier}/{pose}");
            if var == "w2" && std::env::var("HLAB_GK_DUMP").is_ok_and(|d| d.split(';').any(|x| x == want)) {
                let key = |p: P3| p.map(|x| (x * 1e5).round() as i32);
                let (ka, kb) = (key(trest[edge.0 as usize]), key(trest[edge.1 as usize]));
                let mut vs: Vec<usize> = Vec::new();
                for t in &topc.tris {
                    let ks: Vec<[i32; 3]> = t.iter().map(|&v| key(trest[v as usize])).collect();
                    if ks.contains(&ka) && ks.contains(&kb) {
                        vs.extend(t.iter().map(|&v| v as usize).filter(|v| !vs.contains(v)).collect::<Vec<_>>());
                    }
                }
                let row = |j: &[usize; 4], w: &[f32; 4]| -> String {
                    let mut r: Vec<(usize, f32)> = (0..4).map(|q| (j[q], w[q])).filter(|x| x.1 > 0.0).collect();
                    r.sort_by(|a, b| b.1.total_cmp(&a.1));
                    r.iter().map(|(j, w)| format!("{} {w:.2}", short(&topc.names[*j]))).collect::<Vec<_>>().join(", ")
                };
                eprintln!("DUMP {want}: ours {fo0:.1} (hlab {fh0:.1}) at [{:.1},{:.1},{:.1}]", at[0] * 100.0, at[1] * 100.0, at[2] * 100.0);
                for v in vs {
                    let (si, sd) = (0..nsv).map(|i| (i, length(sub(srest[i], trest[v])))).min_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
                    eprintln!("DUMP   v{v} {} moved ours {} hlab {} | ours {} | hlab {} | skin {} ({:.1} cm) {}", cm(trest[v]), cm(sub(po0[v], trest[v])), cm(sub(ph0[v], trest[v])), row(&oj[v], &ow[v]), row(&topc.joints[v], &topc.weights[v]), cm(srest[si]), sd * 100.0, row(&skin_all.joints[si], &skin_all.weights[si]));
                }
            }
        }
    }
    eprintln!("== {body} {top} {tier}: skin {nsv} v / top {} v, k {k:.3}, transfer {} ms, {} covered skin triangles", trest.len(), ours.iter().map(|o| format!("{} {:.0}", o.0, o.3)).collect::<Vec<_>>().join(" / "), covered.len());
    // joints for the triage (cm): neck, left upper arm, hips
    let jn = |n: &str| topc.joint_pos(n).map(|x| x * 100.0);
    println!("GJ\t{body}\t{top}\t{tier}\t{:?}\t{:?}\t{:?}", jn("mixamorig:Neck"), jn("mixamorig:LeftArm"), jn("mixamorig:Hips"));
    // HLAB_GK_WRITE=<dir>: the w2 weights for hlab's tool (design §21.5;
    // the format is a guess at WEIGHTS_FORMAT.md until it arrives): per
    // vertex of the top primitive, in its order, 4 joint names and 4
    // weights, tab separated
    // HLAB_GK_WRITE=<dir> (and HLAB_GK_WRITE_VARIANTS, default w2): hlab's
    // `hlab-garment-weights/1` TSV, <dir>/<variant>/<body>/<top>/
    // weights_<hero|budget>.tsv: one row per vertex of the kit GLB's top
    // primitive in its order, 4 joint names then 4 weights (each f32
    // written exactly), `-` and 0 for an empty slot. Checked before
    // writing: the row count is the GLB's `top_vertices`, every row sums to
    // 1 within 1e-4, and seam copies (vertices at the same position) agree
    // within 1e-4 (hlab rejects the file otherwise); the file reads back
    // bit for bit through `read_weights_tsv`.
    let mesh = if tier == "hero" { "hero" } else { "budget" };
    if let Some(dir) = std::env::var_os("HLAB_GK_WRITE") {
        let wv = std::env::var("HLAB_GK_WRITE_VARIANTS").unwrap_or_else(|_| "w2".into());
        let top_vertices = ex["top_vertices"].as_u64().expect("top_vertices") as usize;
        for (var, oj, ow, _) in ours.iter().filter(|o| wv.split(',').any(|x| x == o.0)) {
            let rows: Vec<Vec<(String, f32)>> = (0..oj.len())
                .map(|v| {
                    let mut r: Vec<(usize, f32)> = (0..4).map(|q| (oj[v][q], ow[v][q])).collect();
                    r.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
                    r.into_iter().map(|(j, w)| if w > 0.0 { (topc.names[j].clone(), w) } else { ("-".to_string(), 0.0) }).collect()
                })
                .collect();
            assert_eq!(rows.len(), top_vertices, "{body} {top} {tier}: rows against top_vertices");
            for (v, r) in rows.iter().enumerate() {
                let s: f32 = r.iter().map(|x| x.1).sum();
                assert!((s - 1.0).abs() <= 1e-4, "{body} {top} {tier} {var}: row {v} sums to {s}");
            }
            check_seams(&topc.raw, &rows, &format!("{body} {top} {tier} {var}"));
            let mut text = String::from("joint1\tjoint2\tjoint3\tjoint4\tweight1\tweight2\tweight3\tweight4\n");
            for r in &rows {
                text += &format!("{}\t{}\n", r.iter().map(|x| x.0.clone()).collect::<Vec<_>>().join("\t"), r.iter().map(|x| format!("{}", x.1)).collect::<Vec<_>>().join("\t"));
            }
            assert_eq!(read_weights_tsv(&text), rows, "{body} {top} {tier} {var}: the file does not read back");
            let d = PathBuf::from(&dir).join(var).join(body).join(top);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join(format!("weights_{mesh}.tsv")), text).unwrap();
        }
    }
    // HLAB_GK_TEMPLATES=<dir>: hlab's own weights (gunzipped
    // <body>/<top>/weights_<mesh>.tsv) through the reader: the row count,
    // the seams, and the GLB's 8-bit weights within 2/255 per joint (8-bit rounding, renormalised), so
    // the reader and the vertex order are hlab's
    if let Some(dir) = std::env::var_os("HLAB_GK_TEMPLATES") {
        let f = PathBuf::from(dir).join(body).join(top).join(format!("weights_{mesh}.tsv"));
        let rows = read_weights_tsv(&std::fs::read_to_string(&f).unwrap_or_else(|e| panic!("{}: {e}", f.display())));
        assert_eq!(rows.len(), topc.raw.len(), "{body} {top} {tier}: template rows");
        check_seams(&topc.raw, &rows, &format!("{body} {top} {tier} template"));
        let mut worst = 0.0f32;
        for v in 0..rows.len() {
            for q in 0..4 {
                let name = short(&topc.names[topc.joints[v][q]]);
                let t: f32 = rows[v].iter().filter(|x| short(&x.0) == name).map(|x| x.1).sum();
                if topc.weights[v][q] > 0.0 {
                    worst = worst.max((t - topc.weights[v][q]).abs());
                }
            }
        }
        assert!(worst <= 2.0 / 255.0, "{body} {top} {tier}: template against the GLB's weights, worst {worst}");
        println!("GT\t{body}\t{top}\t{tier}\t{}\t{worst:.5}", rows.len());
    }
    for l in lines {
        println!("{l}");
    }
}

/// Reads hlab's `hlab-garment-weights/1` TSV: rows of 4 joint names and 4
/// weights; a first row whose fifth field is not a number, `#` rows and
/// blank rows are skipped; `-` or empty names are empty slots.
fn read_weights_tsv(text: &str) -> Vec<Vec<(String, f32)>> {
    let mut out = Vec::new();
    for (i, l) in text.lines().enumerate() {
        if l.trim().is_empty() || l.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = l.split('\t').collect();
        assert_eq!(f.len(), 8, "line {}: {} fields", i + 1, f.len());
        let Ok(w0) = f[4].trim().parse::<f64>() else {
            assert!(out.is_empty(), "line {}: weight {:?}", i + 1, f[4]);
            continue;
        };
        let mut r = Vec::with_capacity(4);
        for q in 0..4 {
            let w = if q == 0 { w0 } else { f[4 + q].trim().parse::<f64>().unwrap() } as f32;
            let n = f[q].trim();
            r.push(if n.is_empty() || n == "-" { ("-".to_string(), 0.0) } else { (n.to_string(), w) });
        }
        out.push(r);
    }
    out
}

/// Seam copies (vertices at the same position, as hlab checks) must agree
/// within 1e-4 per joint, or hlab rejects the file.
fn check_seams(pos: &[P3], rows: &[Vec<(String, f32)>], what: &str) {
    let mut first: HashMap<[u32; 3], usize> = HashMap::new();
    let mut bad = Vec::new();
    for v in 0..rows.len() {
        let key = pos[v].map(f32::to_bits);
        match first.get(&key) {
            Some(&u) => {
                let names: std::collections::BTreeSet<&str> = rows[u].iter().chain(&rows[v]).filter(|x| x.1 > 0.0).map(|x| x.0.as_str()).collect();
                let w = |r: &[(String, f32)], n: &str| r.iter().filter(|x| x.0 == n).map(|x| x.1).sum::<f32>();
                if names.iter().any(|n| (w(&rows[u], n) - w(&rows[v], n)).abs() > 1e-4) {
                    bad.push((u, v));
                }
            }
            None => {
                first.insert(key, v);
            }
        }
    }
    assert!(bad.is_empty(), "{what}: {} seam pairs differ, first {:?}", bad.len(), &bad[..bad.len().min(5)]);
}

/// The five shoulder-extreme probe poses (cast_tail's `PR_EXTREMES`).
const SHOULDER_POSES: [&str; 5] = ["raised_overhead", "far_forward", "far_back", "across_the_chest", "raised_arm"];

/// The cast table's `sh.top` (cast_tail's shoulder rows, ported): triangles
/// of the top folded in the pose (the face normal against the summed
/// normals of the faces round its corners, welded) and not at rest, every
/// corner within `1.4 · 0.16·k` of either upper arm joint's head; both
/// sides summed.
fn shoulder_folds(rest: &[P3], posed: &[P3], tris: &[[u32; 3]], c: &Char, k: f32) -> usize {
    let flipped = |pos: &[P3]| -> Vec<bool> {
        let key = |p: P3| p.map(|x| (x * 1e5).round() as i32);
        let mut weld: HashMap<[i32; 3], usize> = HashMap::new();
        let w: Vec<usize> = rest.iter().map(|&p| { let n = weld.len(); *weld.entry(key(p)).or_insert(n) }).collect();
        let face: Vec<P3> = tris.iter().map(|t| cross(sub(pos[t[1] as usize], pos[t[0] as usize]), sub(pos[t[2] as usize], pos[t[0] as usize]))).collect();
        let mut vn = vec![[0.0f32; 3]; weld.len()];
        for (t, f) in tris.iter().zip(&face) {
            for &i in t {
                for q in 0..3 {
                    vn[w[i as usize]][q] += f[q];
                }
            }
        }
        tris.iter()
            .zip(&face)
            .map(|(t, f)| {
                let Some(fu) = normalize3(*f) else { return false };
                let mut around = [0.0f32; 3];
                for &i in t {
                    for q in 0..3 {
                        around[q] += vn[w[i as usize]][q] - f[q];
                    }
                }
                normalize3(around).is_some_and(|a| dot(fu, a) < 0.0)
            })
            .collect()
    };
    let (r0, r1) = (flipped(rest), flipped(posed));
    let r = 1.4 * 0.16 * k;
    let arms: Vec<P3> = ["mixamorig:LeftArm", "mixamorig:RightArm"].iter().map(|n| c.joint_pos(n)).collect();
    arms.iter()
        .map(|a| tris.iter().enumerate().filter(|(q, t)| r1[*q] && !r0[*q] && t.iter().all(|&i| length(sub(rest[i as usize], *a)) < r)).count())
        .sum()
}

/// The cut top for [`edge_dump`]: rest, posed, triangles, cut -> uncut.
struct EdgeCut<'a> {
    rest: &'a [P3],
    posed: &'a [P3],
    tris: &'a [[u32; 3]],
    map: &'a [usize],
}

/// The uncut top for [`edge_dump`]: its rest, posed with the same rows as
/// the cut, those rows, and the uncut posed with hlab's rows.
struct EdgeTop<'a> {
    c: &'a Char,
    rest: &'a [P3],
    posed: &'a [P3],
    rows: (&'a [[usize; 4]], &'a [[f32; 4]]),
    hlab_posed: &'a [P3],
}

/// Design §21.11 diagnostic: the worst 5 panel edges on a cut top, their
/// triangles, rest/posed dihedral, each corner's rows (these rows, hlab's,
/// the nearest skin vertex's), where they sit (to the neck and the upper arm
/// heads), and how well each cut triangle follows the uncut top it replaces:
/// the uncut vertices under it, posed, against the triangle's own posed
/// interpolation (with these rows and with hlab's), plus the uncut top's own
/// worst edge growth in the same patch.
fn edge_dump(tag: &str, cut: &EdgeCut, top: &EdgeTop, skin: (&Char, &[P3]), panel: &dyn Fn(P3) -> bool, joints: [P3; 3], k: f32) {
    let key = |p: P3| p.map(|x| (x * 1e5).round() as i32);
    let ang = |x: P3, y: P3| dot(x, y).clamp(-1.0, 1.0).acos().to_degrees();
    let edges_of = |rest: &[P3], tris: &[[u32; 3]]| -> Vec<((u32, u32), [usize; 2])> {
        let mut weld: HashMap<[i32; 3], u32> = HashMap::new();
        let id: Vec<u32> = rest.iter().map(|&p| { let n = weld.len() as u32; *weld.entry(key(p)).or_insert(n) }).collect();
        let mut e: HashMap<(u32, u32), (Vec<usize>, (u32, u32))> = HashMap::new();
        for (f, t) in tris.iter().enumerate() {
            for q in 0..3 {
                let (a, b) = (t[q], t[(q + 1) % 3]);
                let (x, y) = (id[a as usize], id[b as usize]);
                if x != y {
                    e.entry((x.min(y), x.max(y))).or_insert((Vec::new(), (a, b))).0.push(f);
                }
            }
        }
        e.into_values().filter(|(fs, _)| fs.len() == 2).map(|(fs, ends)| (ends, [fs[0], fs[1]])).collect()
    };
    let growth = |rest: &[P3], posed: &[P3], tris: &[[u32; 3]], f: [usize; 2]| -> Option<(f32, f32, f32)> {
        let (a0, b0, a1, b1) = (unit_n(rest, tris[f[0]])?, unit_n(rest, tris[f[1]])?, unit_n(posed, tris[f[0]])?, unit_n(posed, tris[f[1]])?);
        let (r, p) = (ang(a0, b0), ang(a1, b1));
        Some((p - r, r, p))
    };
    let inp = |rest: &[P3], t: [u32; 3]| t.iter().all(|&v| panel(rest[v as usize]));
    let mut ce: Vec<(f32, f32, f32, (u32, u32), [usize; 2])> = edges_of(cut.rest, cut.tris)
        .into_iter()
        .filter(|(_, f)| inp(cut.rest, cut.tris[f[0]]) && inp(cut.rest, cut.tris[f[1]]))
        .filter_map(|(e, f)| growth(cut.rest, cut.posed, cut.tris, f).map(|(g, r, p)| (g, r, p, e, f)))
        .collect();
    ce.sort_by(|a, b| b.0.total_cmp(&a.0));
    let ue = edges_of(top.rest, &top.c.tris);
    let tc = top.c;
    let row = |names: &[String], j: &[usize; 4], w: &[f32; 4]| -> String {
        let mut r: Vec<(usize, f32)> = (0..4).map(|q| (j[q], w[q])).filter(|x| x.1 > 0.0).collect();
        r.sort_by(|a, b| b.1.total_cmp(&a.1));
        r.iter().map(|(j, w)| format!("{} {w:.2}", short(&names[*j]))).collect::<Vec<_>>().join(", ")
    };
    let l1 = |a: (&[usize; 4], &[f32; 4]), b: (&[usize; 4], &[f32; 4])| -> f32 {
        let mut m: HashMap<usize, f32> = HashMap::new();
        for q in 0..4 {
            *m.entry(a.0[q]).or_default() += a.1[q];
            *m.entry(b.0[q]).or_default() -= b.1[q];
        }
        m.values().map(|x| x.abs()).sum()
    };
    let (sc, srest) = skin;
    let nsv = srest.len();
    let where_ = |p: P3| format!("neck {:.1} cm, L arm head {:.1} cm, R arm head {:.1} cm, y-neck {:+.1} cm", length(sub(p, joints[0])) * 100.0, length(sub(p, joints[1])) * 100.0, length(sub(p, joints[2])) * 100.0, (p[1] - joints[0][1]) * 100.0);
    eprintln!("EDGES {tag}: {} panel edges on the cut; k {k:.3}", ce.len());
    for (rank, (g, r, p, (a, b), f)) in ce.iter().take(5).enumerate() {
        let (ua, ub) = (cut.map[*a as usize], cut.map[*b as usize]);
        let mid = [0, 1, 2].map(|c| (cut.rest[*a as usize][c] + cut.rest[*b as usize][c]) / 2.0);
        eprintln!("EDGES {tag} #{rank}: growth {g:.1} (rest {r:.1} -> posed {p:.1}) edge c{a}-c{b} (uncut u{ua}-u{ub}) len {:.1} cm at {} | {}", length(sub(cut.rest[*a as usize], cut.rest[*b as usize])) * 100.0, cm(mid), where_(mid));
        for &fi in f {
            let t = cut.tris[fi];
            let lens: Vec<String> = (0..3).map(|q| format!("{:.1}", length(sub(cut.rest[t[q] as usize], cut.rest[t[(q + 1) % 3] as usize])) * 100.0)).collect();
            // the triangle's row spread: largest L1 difference between corners, these rows and hlab's
            let us = t.map(|c| cut.map[c as usize]);
            let sp_o = (0..3).map(|q| l1((&top.rows.0[us[q]], &top.rows.1[us[q]]), (&top.rows.0[us[(q + 1) % 3]], &top.rows.1[us[(q + 1) % 3]]))).fold(0.0f32, f32::max);
            let sp_h = (0..3).map(|q| l1((&tc.joints[us[q]], &tc.weights[us[q]]), (&tc.joints[us[(q + 1) % 3]], &tc.weights[us[(q + 1) % 3]]))).fold(0.0f32, f32::max);
            // the uncut vertices under this triangle: posed against the triangle's posed interpolation
            let [p0, p1, p2] = t.map(|c| cut.rest[c as usize]);
            let n = cross(sub(p1, p0), sub(p2, p0));
            let nn = dot(n, n).max(1e-20);
            let mut under: Vec<(usize, f32, f32)> = Vec::new();
            for (u, &pu) in top.rest.iter().enumerate() {
                let d = sub(pu, p0);
                let h = dot(d, n) / nn.sqrt();
                if h.abs() > 0.012 * k {
                    continue;
                }
                let l1b = dot(cross(sub(p2, p1), sub(pu, p1)), n) / nn;
                let l2b = dot(cross(sub(p0, p2), sub(pu, p2)), n) / nn;
                let l3b = 1.0 - l1b - l2b;
                if l1b < -0.02 || l2b < -0.02 || l3b < -0.02 {
                    continue;
                }
                // ours: the cut's posed corners; the uncut vertex posed with the same rows
                let pc_i = [0, 1, 2].map(|c| l1b * cut.posed[t[0] as usize][c] + l2b * cut.posed[t[1] as usize][c] + l3b * cut.posed[t[2] as usize][c]);
                let rest_i = [0, 1, 2].map(|c| l1b * p0[c] + l2b * p1[c] + l3b * p2[c]);
                // the offset at rest (push, curvature) carried as is
                let off = sub(pu, rest_i);
                let e_o = length(sub(top.posed[u], [0, 1, 2].map(|c| pc_i[c] + off[c])));
                // hlab: its rows on the same corners (uncut posed with hlab's rows at the corners)
                let ph_i = [0, 1, 2].map(|c| l1b * top.hlab_posed[us[0]][c] + l2b * top.hlab_posed[us[1]][c] + l3b * top.hlab_posed[us[2]][c]);
                let rest_h = [0, 1, 2].map(|c| l1b * top.rest[us[0]][c] + l2b * top.rest[us[1]][c] + l3b * top.rest[us[2]][c]);
                let offh = sub(pu, rest_h);
                let e_h = length(sub(top.hlab_posed[u], [0, 1, 2].map(|c| ph_i[c] + offh[c])));
                under.push((u, e_o, e_h));
            }
            let (mo, mh) = (under.iter().map(|x| x.1).fold(0.0f32, f32::max), under.iter().map(|x| x.2).fold(0.0f32, f32::max));
            let (ao, ah) = if under.is_empty() { (0.0, 0.0) } else { (under.iter().map(|x| x.1).sum::<f32>() / under.len() as f32, under.iter().map(|x| x.2).sum::<f32>() / under.len() as f32) };
            eprintln!("EDGES {tag} #{rank}  tri f{fi} c{:?} u{:?} edges {} cm | row spread (L1, max pair) ours {sp_o:.2} hlab {sp_h:.2} | {} uncut v under it: posed off the triangle ours max {:.1} mean {:.1} mm, hlab max {:.1} mean {:.1} mm", t, us, lens.join("/"), under.len(), mo * 1000.0, ao * 1000.0, mh * 1000.0, ah * 1000.0);
            for (q, &c) in t.iter().enumerate() {
                let u = us[q];
                let pr = cut.rest[c as usize];
                let (si, sd) = (0..nsv).map(|s| (s, length(sub(srest[s], pr)))).min_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
                eprintln!("EDGES {tag} #{rank}    c{c} u{u} {} moved {} | ours {} | hlab {} | skin s{si} {:.1} cm: {} | ours-hlab L1 {:.2}", cm(pr), cm(sub(cut.posed[c as usize], pr)), row(&tc.names, &top.rows.0[u], &top.rows.1[u]), row(&tc.names, &tc.joints[u], &tc.weights[u]), sd * 100.0, row(&sc.names, &sc.joints[si], &sc.weights[si]), l1((&top.rows.0[u], &top.rows.1[u]), (&tc.joints[u], &tc.weights[u])));
            }
        }
        // the uncut top in the same patch: its worst edge growth within 1.5 cut-edge lengths of this edge, ours and hlab's rows
        let reach = 1.5 * length(sub(cut.rest[*a as usize], cut.rest[*b as usize]));
        let (mut wo, mut wh) = ((0.0f32, (0u32, 0u32)), (0.0f32, (0u32, 0u32)));
        for (e, f) in &ue {
            let m = [0, 1, 2].map(|c| (top.rest[e.0 as usize][c] + top.rest[e.1 as usize][c]) / 2.0);
            if length(sub(m, mid)) > reach || !inp(top.rest, tc.tris[f[0]]) || !inp(top.rest, tc.tris[f[1]]) {
                continue;
            }
            if let Some((g, _, _)) = growth(top.rest, top.posed, &tc.tris, *f) {
                if g > wo.0 {
                    wo = (g, *e);
                }
            }
            if let Some((g, _, _)) = growth(top.rest, top.hlab_posed, &tc.tris, *f) {
                if g > wh.0 {
                    wh = (g, *e);
                }
            }
        }
        eprintln!("EDGES {tag} #{rank}  uncut patch (within {:.1} cm): worst growth ours {:.1} (u{}-u{}) hlab {:.1} (u{}-u{})", reach * 100.0, wo.0, wo.1 .0, wo.1 .1, wh.0, wh.1 .0, wh.1 .1);
    }
    // the uncut top's own worst 5 panel edges with these rows
    let mut uu: Vec<(f32, f32, f32, (u32, u32))> = ue
        .iter()
        .filter(|(_, f)| inp(top.rest, tc.tris[f[0]]) && inp(top.rest, tc.tris[f[1]]))
        .filter_map(|(e, f)| growth(top.rest, top.posed, &tc.tris, *f).map(|(g, r, p)| (g, r, p, *e)))
        .collect();
    uu.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (g, r, p, (a, b)) in uu.iter().take(5) {
        let mid = [0, 1, 2].map(|c| (top.rest[*a as usize][c] + top.rest[*b as usize][c]) / 2.0);
        let kept = (cut.map.contains(&(*a as usize)), cut.map.contains(&(*b as usize)));
        eprintln!("EDGES {tag} uncut worst: growth {g:.1} (rest {r:.1} -> {p:.1}) u{a}-u{b} at {} kept by the cut {kept:?} | {}", cm(mid), where_(mid));
    }
}
