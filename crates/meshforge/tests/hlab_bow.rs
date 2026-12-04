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
    /// meshforge's skeleton of the file and each skin joint's bone in it.
    skel: meshforge::Skeleton,
    bone_of: Vec<u16>,
}

impl Char {
    fn load(path: &Path) -> Char {
        let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let glb = Glb::parse(&bytes).expect("glb");
        let mats: Vec<String> = glb.json["materials"].as_array().map(|a| a.iter().map(|m| m["name"].as_str().unwrap_or("").to_string()).collect()).unwrap_or_default();
        let prims = glb.json["meshes"][0]["primitives"].as_array().expect("primitives").clone();
        let pi = prims.iter().position(|p| p["material"].as_u64().and_then(|m| mats.get(m as usize)).is_some_and(|n| n == "garments" || n == "clothes")).expect("a garments or clothes primitive");
        let prim = meshforge::io::gltf::read_primitive(&bytes, 0, pi).expect("garments primitive");
        let pos = prim.attribute("POSITION").expect("POSITION");
        let raw: Vec<P3> = pos.chunks(3).map(|c| [c[0], c[1], c[2]]).collect();
        let j = prim.attribute("JOINTS_0").expect("JOINTS_0");
        let w = prim.attribute("WEIGHTS_0").expect("WEIGHTS_0");
        let joints: Vec<[usize; 4]> = j.chunks(4).map(|c| [0, 1, 2, 3].map(|k| c[k] as usize)).collect();
        let weights: Vec<[f32; 4]> = w
            .chunks(4)
            .map(|c| {
                let s: f32 = c.iter().sum();
                [0, 1, 2, 3].map(|k| c[k] / s.max(1e-9))
            })
            .collect();
        let tris: Vec<[u32; 3]> = prim.indices.chunks(3).map(|c| [c[0], c[1], c[2]]).collect();
        let morphs: Vec<Vec<(u32, P3)>> = prim
            .targets
            .iter()
            .map(|t| {
                t.iter()
                    .find(|c| c.name == "POSITION")
                    .map(|c| c.deltas.indices.iter().zip(&c.deltas.values).map(|(&i, &d)| (i, d)).collect())
                    .unwrap_or_default()
            })
            .collect();
        let skin = &glb.json["skins"][0];
        let nodes: Vec<usize> = skin["joints"].as_array().expect("joints").iter().map(|x| x.as_u64().unwrap() as usize).collect();
        let all = glb.node_names();
        let names: Vec<String> = nodes.iter().map(|&n| all[n].clone()).collect();
        let (_, m) = glb.accessor(skin["inverseBindMatrices"].as_u64().expect("ibm") as usize).expect("ibm accessor");
        let ibm: Vec<Mat4> = m.chunks(16).map(|c| c.try_into().unwrap()).collect();
        let (scene, _) = meshforge::io::gltf::import_with(&bytes, &meshforge::io::gltf::ImportOptions::default(), None).expect("import");
        let o = scene.objects.iter().find(|o| o.mesh.skin_weights().is_some()).expect("a skinned object");
        let skel = scene.skeletons[o.skeleton.unwrap()].clone();
        let bone_of: Vec<u16> = names
            .iter()
            .map(|n| skel.bones.iter().position(|b| b.name == *n || short(&b.name) == short(n)).unwrap_or_else(|| panic!("joint {n} not in the skeleton")) as u16)
            .collect();
        Char { glb, raw, tris, joints, weights, morphs, nodes, names, ibm, skel, bone_of }
    }

    /// Skinned positions at animation `ai` (`None` = rest), its morph
    /// weights applied first.
    fn posed(&self, ai: Option<usize>) -> Vec<P3> {
        self.posed_with(ai, &self.joints, &self.weights)
    }

    /// The file's rows after the trunk profile pass at `strength`, applied
    /// to the clothes rows themselves (design §20.14: the pass is local and
    /// affine in the row, so on rows transferred from the body it stands in
    /// for the pass on the body followed by hlab's transfer).
    fn profiled(&self, rest: &[P3], strength: f32) -> (Vec<[usize; 4]>, Vec<[f32; 4]>, usize) {
        let mut rows: Vec<meshforge::weights::Influences4> = (0..self.raw.len()).map(|v| ([0, 1, 2, 3].map(|q| self.bone_of[self.joints[v][q]]), self.weights[v])).collect();
        let n = meshforge::weights::trunk_profile_rows(&self.skel, rest, &mut rows, strength);
        let back: HashMap<u16, usize> = self.bone_of.iter().enumerate().map(|(j, &b)| (b, j)).collect();
        let joints = rows.iter().map(|r| r.0.map(|b| *back.get(&b).unwrap_or(&0))).collect();
        let weights = rows.iter().map(|r| r.1).collect();
        (joints, weights, n)
    }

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
    // HLAB_BOW_TP="0.5,1": also the bf7ce02 rows after the trunk profile
    // pass at each strength (§20.14)
    let tps: Vec<f32> = std::env::var("HLAB_BOW_TP").unwrap_or_default().split(',').filter_map(|x| x.trim().parse().ok()).collect();
    let mut tp_rows: Vec<String> = Vec::new();
    let mut tp_over = vec![0usize; tps.len()];
    let mut base_over = 0usize;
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
        base_over += (fb > fm + 10.0) as usize;
        let mut cells = format!("{body} | {tier} | {pose} | MH {fm:.1} | bf7ce02 {fb:.1}");
        for (i, &t) in tps.iter().enumerate() {
            let (j2, w2, nw) = bf.profiled(&rest, t);
            let p2 = bf.posed_with(Some(ai), &j2, &w2);
            let (f2, _, c2, _) = fold(&rest, &p2, &bf.tris, &panel);
            tp_over[i] += (f2 > fm + 10.0) as usize;
            cells += &format!(" | tp {t} {f2:.1} at {} ({nw} rows)", cm(c2));
        }
        tp_rows.push(cells);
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
    if !tps.is_empty() {
        eprintln!("== trunk profile table (ours, measured on hlab's files; fold in degrees, worst edge's rest centre):");
        for r in &tp_rows {
            eprintln!("   {r}");
        }
        eprintln!("== cells more than 10 deg worse than MakeHuman (our measure): bf7ce02 {base_over} of {checked}; {}", tps.iter().zip(&tp_over).map(|(t, n)| format!("tp {t}: {n}")).collect::<Vec<_>>().join(", "));
    }
    assert!(checked > 0, "no cell measured");
}
