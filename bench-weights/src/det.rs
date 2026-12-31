//! `--det-hash`: the CC0 cases of `crates/meshforge/tests/determinism.rs`
//! (same inputs, options and FNV-1a 64 hash), so native and wasm32 hashes
//! can be compared. The dev-dependencies of meshforge's tests do not build
//! for wasm32-wasip1, so the cases are repeated here. The synthetic cases
//! are left out: their inputs come from `f32::sin`/`cos`, which differ
//! between targets, so their meshes would not be the same. `pose/leg` (a
//! posed mesh through the command session) is synthetic but trig-free in
//! its input, and runs first.

use meshforge::weights::{
    auto_weights_with, transfer_weights_with, AutoWeightsOptions, Influences4, ShoulderStyle,
    SkinnedMeshRef, TransferOptions, TriMeshRef, WeightsOutput,
};
use meshforge::{Point3, Skeleton};
use std::path::PathBuf;

fn fnv(h: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *h ^= b as u64;
        *h = h.wrapping_mul(0x100_0000_01b3);
    }
}

fn hash_rows(h: &mut u64, rows: &[Influences4]) {
    for (j, w) in rows {
        for k in 0..4 {
            fnv(h, &j[k].to_le_bytes());
            fnv(h, &w[k].to_bits().to_le_bytes());
        }
    }
}

fn hash_out(o: &WeightsOutput) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    hash_rows(&mut h, &o.weights);
    if let Some(w8) = &o.weights8 {
        for (j, w) in w8 {
            for k in 0..8 {
                fnv(&mut h, &j[k].to_le_bytes());
                fnv(&mut h, &w[k].to_bits().to_le_bytes());
            }
        }
    }
    h
}

fn dir() -> Option<PathBuf> {
    [
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../testdata/cc0/makehuman"),
        PathBuf::from("/cc0/makehuman"),
    ]
    .into_iter()
    .find(|d| d.join("body_phone.obj").exists())
}

fn load_obj(text: &str) -> (Vec<Point3>, Vec<u32>) {
    let mut p = Vec::new();
    let mut t = Vec::new();
    for l in text.lines() {
        let mut it = l.split_whitespace();
        match it.next() {
            Some("v") => {
                let v: Vec<f32> = it.take(3).map(|x| x.parse().unwrap()).collect();
                p.push([v[0], v[1], v[2]]);
            }
            Some("f") => {
                let f: Vec<u32> = it
                    .map(|x| x.split('/').next().unwrap().parse::<u32>().unwrap() - 1)
                    .collect();
                for k in 1..f.len() - 1 {
                    t.extend_from_slice(&[f[0], f[k], f[k + 1]]);
                }
            }
            _ => {}
        }
    }
    (p, t)
}

fn load_skeleton(text: &str) -> Skeleton {
    let mut s = Skeleton::new();
    for l in text.lines() {
        if l.starts_with('#') || l.trim().is_empty() {
            continue;
        }
        let f: Vec<&str> = l.split_whitespace().collect();
        let parent: i32 = f[1].parse().unwrap();
        let mut m = [0f32; 16];
        m[0] = 1.0;
        m[5] = 1.0;
        m[10] = 1.0;
        m[15] = 1.0;
        for c in 0..3 {
            m[12 + c] = f[2 + c].parse().unwrap();
        }
        s.add_bone(f[0], (parent >= 0).then_some(parent as u16), m)
            .unwrap();
    }
    s
}

/// The synthetic leg of `src/command/tests_pose.rs` (`pose_hash_batch`):
/// `testdata/synth/arm.obj` weighted to a hip and a knee and posed. FNV-1a
/// 64 over the posed positions (`preview_buffers`, smooth) as f32 bits.
/// The pose uses libm trigonometry, so native and wasm32 agree.
fn pose_leg_hash() -> u64 {
    const LEG_OBJ: &str = include_str!("../..//testdata/synth/arm.obj");
    fn b64(data: &[u8]) -> String {
        const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut s = String::new();
        for c in data.chunks(3) {
            let n = ((c[0] as u32) << 16)
                | ((*c.get(1).unwrap_or(&0) as u32) << 8)
                | *c.get(2).unwrap_or(&0) as u32;
            for k in 0..4 {
                if k <= c.len() {
                    s.push(A[((n >> (18 - 6 * k)) & 63) as usize] as char);
                } else {
                    s.push('=');
                }
            }
        }
        s
    }
    let batch = format!(
        r#"[{{"op":"import_obj","name":"leg","data":"{}"}},{{"op":"auto_weights","objects":["leg"],"skeleton":"rig","joints":[{{"name":"hip","head":[0,0,0]}},{{"name":"knee","parent":"hip","head":[0,1,0],"tail":[0,2,0]}}]}},{{"op":"pose","object":"leg","rotations":{{"knee":[60,0,0],"hip":[-15,10,5]}}}}]"#,
        b64(LEG_OBJ.as_bytes())
    );
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(&batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for x in s.preview_buffers("leg", false).unwrap().positions {
        fnv(&mut h, &x.to_bits().to_le_bytes());
    }
    h
}

/// Weight editing (`weights_smooth`, `vertex_group_assign`,
/// `weights_normalize` with a lock, `weights_clean`, `weights_limit`, a
/// weight layer) on the leg of `pose/leg`, then posed. FNV-1a 64 over the
/// skin weights (joint, weight bits), the layer and the posed positions.
/// Serial f64 sums and libm trigonometry: native and wasm32 agree.
fn rig_weights_hash() -> u64 {
    const LEG_OBJ: &str = include_str!("../..//testdata/synth/arm.obj");
    fn b64(data: &[u8]) -> String {
        const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut s = String::new();
        for c in data.chunks(3) {
            let n = ((c[0] as u32) << 16)
                | ((*c.get(1).unwrap_or(&0) as u32) << 8)
                | *c.get(2).unwrap_or(&0) as u32;
            for k in 0..4 {
                if k <= c.len() {
                    s.push(A[((n >> (18 - 6 * k)) & 63) as usize] as char);
                } else {
                    s.push('=');
                }
            }
        }
        s
    }
    let batch = format!(
        r#"[{{"op":"import_obj","name":"leg","data":"{}"}},{{"op":"auto_weights","objects":["leg"],"skeleton":"rig","joints":[{{"name":"hip","head":[0,0,0]}},{{"name":"knee","parent":"hip","head":[0,1,0],"tail":[0,2,0]}}]}},{{"op":"weights_smooth","object":"leg","factor":0.4,"repeat":3}},{{"op":"vertex_group_assign","object":"leg","group":"knee","weight":0.3,"mode":"add","select":{{"in_box":{{"min":[-1,0.6,-1],"max":[1,1.2,1]}},"domain":"vertices"}}}},{{"op":"weights_normalize","object":"leg","lock":["hip"]}},{{"op":"weights_clean","object":"leg","threshold":0.05,"keep_single":true,"normalize":true}},{{"op":"weights_limit","object":"leg","limit":2}},{{"op":"weights_smooth","object":"leg","group":"knee","factor":0.7,"repeat":2,"select":{{"in_box":{{"min":[-1,0.5,-1],"max":[1,1.5,1]}},"domain":"vertices"}}}},{{"op":"weights_normalize","object":"leg"}},{{"op":"vertex_group_add","object":"leg","group":"mask"}},{{"op":"vertex_group_assign","object":"leg","group":"mask","weight":0.7,"select":{{"in_box":{{"min":[-1,1.5,-1],"max":[1,3,1]}},"domain":"vertices"}}}},{{"op":"weights_smooth","object":"leg","group":"mask","repeat":4}},{{"op":"pose","object":"leg","rotations":{{"knee":[40,0,10]}}}}]"#,
        b64(LEG_OBJ.as_bytes())
    );
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(&batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let o = s.object("leg").unwrap();
    let w = o.mesh.skin_weights().unwrap();
    for v in 0..w.len() {
        for i in w.get(v) {
            fnv(&mut h, &i.bone.to_le_bytes());
            fnv(&mut h, &i.weight.to_bits().to_le_bytes());
        }
        fnv(&mut h, &[0xff]);
    }
    let mask = o
        .mesh
        .attr(meshforge::AttrDomain::Vertex, "mask")
        .and_then(|d| d.as_f32())
        .unwrap();
    for x in mask {
        fnv(&mut h, &x.to_bits().to_le_bytes());
    }
    for x in s.preview_buffers("leg", false).unwrap().positions {
        fnv(&mut h, &x.to_bits().to_le_bytes());
    }
    h
}

/// Rig constraints of every type on a robot arm and a second chain, on top
/// of a keyed action, then baked and sampled: FNV-1a 64 over the shown
/// positions live and baked. f64 sums, sqrt and libm trigonometry: native
/// and wasm32 agree.
fn rig_constraints_hash() -> u64 {
    let batch = r#"[{"op":"create_skeleton","name":"rig","joints":[{"name":"base","head":[0,0,0]},{"name":"upper","parent":"base","head":[0,1,0]},{"name":"lower","parent":"upper","head":[0,2,0.1]},{"name":"hand","parent":"lower","head":[0,3,0]},{"name":"ctrl","parent":"base","head":[1.2,1.5,0.4]},{"name":"t0","parent":"base","head":[-1,0,0]},{"name":"t1","parent":"t0","head":[-1.5,0.3,0]},{"name":"t2","parent":"t1","head":[-2,0.5,0]},{"name":"t3","parent":"t2","head":[-2.5,0.6,0]},{"name":"t4","parent":"t3","head":[-3,0.5,0]},{"name":"a","parent":"base","head":[0,0,2]},{"name":"b","parent":"base","head":[1,0,2]},{"name":"c","parent":"base","head":[2,0,2]},{"name":"d","parent":"base","head":[3,0,2]}]},{"op":"create_primitive","kind":"cube","name":"m","size":3},{"op":"subdivide","object":"m","levels":2},{"op":"auto_weights","objects":["m"],"skeleton":"rig"},{"op":"constraint_add","object":"m","joint":"hand","constraint":{"type":"ik","target":"ctrl","pole":[0,2,3],"pole_angle":20}},{"op":"constraint_add","object":"m","joint":"t4","constraint":{"type":"ik","target":[-1.2,1.4,0.6],"chain_length":4,"iterations":60,"limits":{"t1":{"x":[-40,40],"y":[0,0],"z":[-90,30]},"t2":{"z":[-60,60]}}}},{"op":"constraint_add","object":"m","joint":"a","constraint":{"type":"copy_transforms","target":"ctrl","space":"local","influence":0.4}},{"op":"constraint_add","object":"m","joint":"a","constraint":{"type":"limit_rotation","x":[-10,10],"y":[-5,20],"z":[-3,3]}},{"op":"constraint_add","object":"m","joint":"b","constraint":{"type":"damped_track","target":"hand","track_axis":"-z","influence":0.7}},{"op":"constraint_add","object":"m","joint":"b","constraint":{"type":"copy_location","target":"a","axes":["x","z"],"offset":true,"space":"pose"}},{"op":"constraint_add","object":"m","joint":"c","constraint":{"type":"track_to","target":"lower"}},{"op":"constraint_add","object":"m","joint":"c","constraint":{"type":"stretch_to","target":"hand","bulge":0.5}},{"op":"constraint_add","object":"m","joint":"c","constraint":{"type":"limit_scale","x":[0.8,1.2],"y":[0.5,1.5]}},{"op":"constraint_add","object":"m","joint":"d","constraint":{"type":"child_of","target":"ctrl","use_scale":false}},{"op":"constraint_add","object":"m","joint":"d","constraint":{"type":"copy_rotation","target":"b","mix":"add","influence":0.5}},{"op":"constraint_add","object":"m","joint":"d","constraint":{"type":"copy_scale","target":"c","power":0.5}},{"op":"constraint_add","object":"m","joint":"d","constraint":{"type":"limit_location","y":[0,1]}},{"op":"keyframe","action":"go","skeleton":"rig","frame":0,"joints":{"ctrl":{"translation":[0,0,0],"euler":[0,0,0]},"base":{"euler":[0,0,0]}}},{"op":"keyframe","action":"go","skeleton":"rig","frame":10,"joints":{"ctrl":{"translation":[-0.9,0.6,0.8],"euler":[30,50,-20]},"base":{"euler":[5,40,10]}}},{"op":"constraint_bake","object":"m","action":"baked","from":"go"},{"op":"sample_action","action":"go","frame":7}]"#;
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut add = |s: &meshforge::command::Session| {
        for x in s.preview_buffers("m", false).unwrap().positions {
            assert!(x.is_finite());
            fnv(&mut h, &x.to_bits().to_le_bytes());
        }
    };
    add(&s);
    let out = s.apply_json(r#"[{"op":"constraint_remove","object":"m","all":true},{"op":"sample_action","action":"baked","frame":7}]"#);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    add(&s);
    h
}

/// `weights_adjust` and `weights_mirror` on a subdivided cube weighted by
/// position boxes: FNV-1a 64 over the skin weights (joint, weight bits).
fn rig_weights_mirror_hash() -> u64 {
    let batch = r#"[{"op":"create_skeleton","name":"rig","joints":[{"name":"mid","head":[0,0,0]},{"name":"arm_l","parent":"mid","head":[1,0,0]},{"name":"arm_r","parent":"mid","head":[-1,0,0]}]},{"op":"create_primitive","kind":"cube","name":"m","size":4},{"op":"subdivide","object":"m","levels":3},{"op":"vertex_group_assign","object":"m","group":"mid","skeleton":"rig"},{"op":"vertex_group_assign","object":"m","group":"arm_l","weight":0.9,"select":{"in_box":{"min":[0.6,-9,-9],"max":[9,9,9]},"domain":"vertices"}},{"op":"weights_smooth","object":"m","factor":0.6,"repeat":3},{"op":"weights_adjust","object":"m","group":"arm_l","offset":-0.05,"gain":1.3,"normalize":true},{"op":"weights_mirror","object":"m","from":"positive"},{"op":"weights_adjust","object":"m","steps":50,"normalize":true}]"#;
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let w = s.object("m").unwrap().mesh.skin_weights().unwrap();
    for v in 0..w.len() {
        for i in w.get(v) {
            fnv(&mut h, &i.bone.to_le_bytes());
            fnv(&mut h, &i.weight.to_bits().to_le_bytes());
        }
        fnv(&mut h, &[0xff]);
    }
    h
}

/// The same with the sides swapped, an inverted group and a weight layer:
/// FNV-1a 64 over the skin weights and the layer's bits.
fn rig_weights_swap_hash() -> u64 {
    let batch = r#"[{"op":"create_skeleton","name":"rig","joints":[{"name":"mid","head":[0,0,0]},{"name":"arm_l","parent":"mid","head":[1,0,0]},{"name":"arm_r","parent":"mid","head":[-1,0,0]}]},{"op":"create_primitive","kind":"cube","name":"m","size":4},{"op":"subdivide","object":"m","levels":3},{"op":"vertex_group_assign","object":"m","group":"mid","skeleton":"rig"},{"op":"vertex_group_assign","object":"m","group":"arm_l","weight":0.7,"select":{"in_box":{"min":[0.6,-9,-9],"max":[9,9,9]},"domain":"vertices"}},{"op":"weights_smooth","object":"m","factor":0.6,"repeat":3},{"op":"weights_adjust","object":"m","group":"arm_l","gain":0.9,"invert":true,"normalize":true},{"op":"weights_mirror","object":"m"},{"op":"vertex_group_add","object":"m","group":"mask"},{"op":"vertex_group_assign","object":"m","group":"mask","weight":0.8,"select":{"in_box":{"min":[-9,0.2,-9],"max":[-0.4,9,9]},"domain":"vertices"}},{"op":"weights_smooth","object":"m","group":"mask","factor":0.4,"repeat":2},{"op":"weights_adjust","object":"m","group":"mask","offset":0.1,"gain":0.7,"invert":true},{"op":"weights_mirror","object":"m","group":"mask"},{"op":"weights_mirror","object":"m","group":"mask","from":"negative","axis":"z"}]"#;
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let m = &s.object("m").unwrap().mesh;
    let w = m.skin_weights().unwrap();
    for v in 0..w.len() {
        for i in w.get(v) {
            fnv(&mut h, &i.bone.to_le_bytes());
            fnv(&mut h, &i.weight.to_bits().to_le_bytes());
        }
        fnv(&mut h, &[0xff]);
    }
    let mask = m.attr(meshforge::attr::AttrDomain::Vertex, "mask");
    for x in mask.and_then(|d| d.as_f32()).unwrap() {
        fnv(&mut h, &x.to_bits().to_le_bytes());
    }
    h
}

/// `hair_fur` on a cube and on an ico sphere, neither unwrapped, the second
/// with gravity and with fins from 20 degrees: FNV-1a 64 over positions, UVs
/// and normals of shells and fins.
fn hair_fur_hash() -> u64 {
    use meshforge::attr::{AttrDomain, NORMAL, UV0};
    let batch = r#"[{"op":"create_primitive","kind":"cube","name":"c","size":0.2},{"op":"create_primitive","kind":"ico_sphere","name":"b","radius":0.1,"subdivisions":2},{"op":"hair_fur","object":"c","length":0.02,"layers":4,"texture":{"size":16}},{"op":"hair_fur","object":"b","length":0.02,"layers":3,"uv_scale":8,"gravity":0.7,"fin_min_angle_deg":20,"texture":{"size":16}}]"#;
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for name in ["c_fur", "c_fur_fins", "b_fur", "b_fur_fins"] {
        let m = &s.object(name).unwrap().mesh;
        let uv = m.attr(AttrDomain::Corner, UV0).and_then(|a| a.as_vec2()).unwrap();
        let n = m.attr(AttrDomain::Corner, NORMAL).and_then(|a| a.as_vec3()).unwrap();
        for f in m.faces() {
            for e in m.face_halfedges(f) {
                let (p, e) = (m.position(m.from_vertex(e)), e.index());
                for x in p.iter().chain(&uv[e]).chain(&n[e]) {
                    fnv(&mut h, &x.to_bits().to_le_bytes());
                }
            }
        }
        fnv(&mut h, &(m.vertex_slots() as u32).to_le_bytes());
    }
    h
}

/// The wave-2 edit commands on libm/IEEE-only inputs (an ico sphere, grids
/// and cubes): `smooth` (plain and Taubin), `symmetrize`, `convex_hull`,
/// `spin`, `screw`, `triangulate`, `tris_to_quads` and `separate`. FNV-1a
/// 64 over the resulting objects' positions as f32 bits.
fn edit_wave2_hash() -> u64 {
    let batch = r#"[{"op":"create_primitive","kind":"ico_sphere","name":"i","subdivisions":3},{"op":"smooth","object":"i","repeat":3,"taubin":true},{"op":"smooth","object":"i","factor":0.3,"repeat":2,"preserve_volume":true},{"op":"symmetrize","object":"i","axis":"x","keep":"positive","offset":0.05},{"op":"convex_hull","object":"i","name":"h"},{"op":"create_primitive","kind":"grid","name":"g","nx":3,"ny":2,"center":[1.5,0,0]},{"op":"spin","object":"g","angle_deg":270,"steps":9},{"op":"triangulate","object":"g"},{"op":"tris_to_quads","object":"g"},{"op":"create_primitive","kind":"circle","name":"c","segments":8,"center":[1,0,0]},{"op":"screw","object":"c","axis":[0,0,1],"offset":0.5,"turns":2,"steps":6},{"op":"create_primitive","kind":"cube","name":"a"},{"op":"create_primitive","kind":"cube","name":"b","center":[3,0,0]},{"op":"join","objects":["a","b"],"name":"pair"},{"op":"separate","object":"pair","by":"loose"}]"#;
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for name in ["i", "h", "g", "c", "pair", "pair.1"] {
        for x in s.preview_buffers(name, false).unwrap().positions {
            fnv(&mut h, &x.to_bits().to_le_bytes());
        }
    }
    h
}

/// The wave-6 edit commands (edit-c): proportional `transform` (straight and
/// connected distance), `edge_slide` (plain, even), `vertex_slide`,
/// `bridge` with chains, a curve and a profile, border
/// vertices dissolved and `limited_dissolve` with delimits, on grids. FNV-1a
/// 64 over the objects' flat preview buffers (positions, UVs, indices).
fn edit_wave6_hash() -> u64 {
    let batch = r#"[{"op":"create_primitive","kind":"grid","name":"g","nx":12,"ny":12,"size_x":2,"size_y":2},{"op":"transform","object":"g","vertices":[84],"translate":[0.05,0.02,0.6],"rotate_deg":[10,20,30],"scale":[1.2,1.1,1],"proportional":{"radius":0.8,"falloff":"smooth"}},{"op":"transform","object":"g","vertices":[30,31],"translate":[0,0,-0.3],"proportional":{"radius":0.5,"falloff":"sphere","connected":true}},{"op":"edge_slide","object":"g","edges":[[4,17],[17,30],[30,43],[43,56],[56,69]],"factor":0.4},{"op":"edge_slide","object":"g","edges":[[121,122],[122,123],[123,124]],"factor":-0.6,"even":true},{"op":"vertex_slide","object":"g","edges":[[60,61],[88,101]],"factor":0.3},{"op":"dissolve","object":"g","vertices":[1,2,6,168]},{"op":"create_primitive","kind":"grid","name":"b","nx":6,"ny":2,"size_x":6,"size_y":2},{"op":"bridge","object":"b","chains":[[0,14],[6,20]],"cuts":4,"interpolation":"surface","profile":0.3,"profile_shape":"sphere"},{"op":"create_primitive","kind":"grid","name":"d","nx":6,"ny":6},{"op":"mark_seam","object":"d","edges":[[2,9],[9,16],[16,23],[23,30],[30,37],[37,44]]},{"op":"limited_dissolve","object":"d","delimit":["seam","material","uv","sharp"]}]"#;
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for name in ["g", "b", "d"] {
        let b = s.preview_buffers(name, true).unwrap();
        for x in b.positions.iter().chain(b.uvs.iter().flatten()) {
            fnv(&mut h, &x.to_bits().to_le_bytes());
        }
        for i in b.indices {
            fnv(&mut h, &i.to_le_bytes());
        }
    }
    h
}

/// Knife cuts right through along closed lines and other meshes'
/// outlines, on a turned cube and a grid with merged faces: FNV-1a 64 over
/// the flat preview buffers (positions, UVs, indices).
fn edit_knife_hash() -> u64 {
    let batch = r#"[{"op":"create_primitive","kind":"cube","name":"b","size":2},{"op":"subdivide","object":"b","levels":2},{"op":"transform","object":"b","rotate_deg":[20,35,10],"translate":[3,-1,0.5]},{"op":"knife","object":"b","points":[[2.4,0.4,4],[3.3,0.5,4],[4.1,-0.6,4],[3.1,-1.2,4]],"direction":[0,0,-1],"closed":true,"through":true},{"op":"knife","object":"b","points":[[0,-1.3,2],[6,-0.4,2],[2,-0.2,2],[5,-1.9,2]],"direction":[0.1,-0.2,-1],"closed":true,"through":true},{"op":"create_primitive","kind":"grid","name":"g","nx":5,"ny":4,"size_x":3,"size_y":2},{"op":"dissolve","object":"g","edges":[[7,8],[8,9],[14,20]]},{"op":"knife","object":"g","points":[[-1.1,-0.7,0],[0.9,0.6,0],[-0.8,0.65,0],[1.05,-0.55,0]],"direction":[0,0,-1],"closed":true,"through":true},{"op":"create_primitive","kind":"ico_sphere","name":"s","radius":0.6,"subdivisions":2},{"op":"knife_project","object":"g","cutter":"s","direction":[0.2,0.1,-1],"through":true},{"op":"create_primitive","kind":"cylinder","name":"c","radius":0.3,"height":6,"segments":9,"center":[3,-1,0.5]},{"op":"knife_project","object":"b","cutter":"c","direction":[0,-1,0],"through":true}]"#;
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for name in ["b", "g"] {
        let b = s.preview_buffers(name, true).unwrap();
        for x in b.positions.iter().chain(b.uvs.iter().flatten()) {
            fnv(&mut h, &x.to_bits().to_le_bytes());
        }
        for i in b.indices {
            fnv(&mut h, &i.to_le_bytes());
        }
    }
    h
}

/// Live boolean modifiers (operands by name, with their own modifiers,
/// moved after the modifier was added) on cubes and an ico sphere:
/// FNV-1a 64 over the evaluated positions as f32 bits.
fn modifiers_boolean_hash() -> u64 {
    let batch = r#"[{"op":"create_primitive","kind":"cube","name":"plate","size":[2,0.4,1]},{"op":"create_primitive","kind":"cube","name":"slot","size":[0.2,1,0.4],"center":[-0.6,0,0]},{"op":"add_modifier","object":"slot","modifier":{"type":"array","count":4,"offset":[0.4,0,0]}},{"op":"set_modifiers","object":"plate","modifiers":[{"type":"bevel","width":0.05,"segments":2,"angle_deg":30},{"type":"boolean","with":"slot","mode":"difference"},{"type":"subdivide","levels":1}]},{"op":"create_primitive","kind":"cube","name":"u","center":[1.5,2,0]},{"op":"create_primitive","kind":"ico_sphere","name":"ball","subdivisions":2,"center":[2,2.3,0.2]},{"op":"set_modifiers","object":"u","modifiers":[{"type":"boolean","with":"ball","mode":"union"},{"type":"mirror","axis":"x"},{"type":"subdivide","levels":1}]},{"op":"transform","object":"slot","target":"object","translate":[0.05,0,0.1]},{"op":"transform","object":"ball","target":"object","translate":[0,0,-0.1]}]"#;
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for name in ["plate", "u"] {
        let o = s.object(name).unwrap();
        let info = o.modifiers_info();
        assert!(
            info.stages.iter().all(|st| st.error.is_none()),
            "{name}: {:?}",
            info.stages
        );
        for x in s.preview_buffers(name, false).unwrap().positions {
            fnv(&mut h, &x.to_bits().to_le_bytes());
        }
    }
    h
}

/// Weld, smooth and cast modifiers (mod-weld track) on trig-free inputs:
/// a subdivided cube cast to a sphere, smoothed and cast again (cylinder
/// about an off-origin centre with a radius, cuboid), and grids squeezed
/// along one axis then welded (all, connected) and smoothed. FNV-1a 64
/// over the evaluated positions as f32 bits. f64 sums in a fixed order,
/// sqrt and divisions only: native, wasm32, rayon and no-rayon agree.
fn modifiers_weld_hash() -> u64 {
    let batch = r#"[{"op":"create_primitive","kind":"cube","name":"c"},{"op":"set_modifiers","object":"c","modifiers":[{"type":"subdivide","levels":3},{"type":"cast","factor":0.8},{"type":"smooth","factor":0.6,"repeat":5,"axes":"xy"},{"type":"cast","shape":"cylinder","factor":0.5,"radius":0.7,"center":[0.1,0,0.05]},{"type":"cast","shape":"cuboid","factor":0.3}]},{"op":"create_primitive","kind":"grid","name":"g","nx":20,"ny":20,"size_x":1,"size_y":1},{"op":"set_modifiers","object":"g","modifiers":[{"type":"transform","scale":[0.1,1,1]},{"type":"weld","distance":0.012},{"type":"smooth","factor":0.5,"repeat":2}]},{"op":"create_primitive","kind":"grid","name":"k","nx":20,"ny":20,"size_x":1,"size_y":1},{"op":"set_modifiers","object":"k","modifiers":[{"type":"transform","scale":[1,0.1,1]},{"type":"weld","distance":0.008,"mode":"connected"}]}]"#;
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for name in ["c", "g", "k"] {
        let o = s.object(name).unwrap();
        let info = o.modifiers_info();
        assert!(
            info.stages.iter().all(|st| st.error.is_none() && st.warnings.is_empty()),
            "{name}: {:?}",
            info.stages
        );
        for x in s.preview_buffers(name, false).unwrap().positions {
            fnv(&mut h, &x.to_bits().to_le_bytes());
        }
    }
    h
}

/// The deform modifiers (lattice B-spline and Catmull-Rom, wave along the
/// normals; twist with a turned origin, bend with limits, taper with a
/// lock, stretch, a one-axis wave) on an ico sphere and a subdivided bar:
/// FNV-1a 64 over the evaluated positions as f32 bits. libm and IEEE
/// operations only.
fn modifiers_deform_hash() -> u64 {
    let batch = r#"[{"op":"create_primitive","kind":"ico_sphere","name":"s","subdivisions":3},{"op":"set_modifiers","object":"s","modifiers":[{"type":"lattice","resolution":[4,3,5],"points":[{"index":[1,1,4],"offset":[0,0,0.4]},{"index":[3,0,0],"position":[1.3,-1.2,-1.1]}]},{"type":"lattice","resolution":[3,3,3],"interpolation":"catmull_rom","bounds_min":[-0.8,-0.8,-0.8],"bounds_max":[0.8,0.8,0.8],"points":[{"index":[1,1,1],"offset":[0.1,0.2,0]}]},{"type":"wave","time":6,"width":0.6,"narrowness":3,"height":0.1,"along_normals":true}]},{"op":"create_primitive","kind":"cube","name":"b","size":[0.4,0.4,3]},{"op":"subdivide","object":"b","levels":2},{"op":"set_modifiers","object":"b","modifiers":[{"type":"simple_deform","mode":"twist","axis":"z","angle_deg":120,"origin":[0.1,0,0.2],"origin_rotate_deg":[10,20,30]},{"type":"simple_deform","mode":"bend","axis":"x","angle_deg":80,"limits":[0.1,0.9]},{"type":"simple_deform","mode":"taper","axis":"z","factor":0.4,"lock":["y"]},{"type":"simple_deform","mode":"stretch","axis":"y","factor":-0.3},{"type":"wave","time":3.5,"motion_y":false,"cyclic":false,"start":[0.2,0],"height":0.05,"width":0.5}]}]"#;
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for name in ["s", "b"] {
        let o = s.object(name).unwrap();
        let info = o.modifiers_info();
        assert!(
            info.stages.iter().all(|st| st.error.is_none() && st.warnings.is_empty()),
            "{name}: {:?}",
            info.stages
        );
        for x in s.preview_buffers(name, false).unwrap().positions {
            fnv(&mut h, &x.to_bits().to_le_bytes());
        }
    }
    h
}

/// Live shrinkwrap modifiers (nearest with outside_surface after a
/// subdivide; project along -z with above_surface, then a relative
/// wireframe) onto an ico sphere moved after they were added, and a
/// wireframe after a subdivide: FNV-1a 64 over the evaluated positions as
/// f32 bits.
fn modifiers_wrap_hash() -> u64 {
    let batch = r#"[{"op":"create_primitive","kind":"ico_sphere","name":"ball","subdivisions":3},{"op":"create_primitive","kind":"cube","name":"cage","size":1.6},{"op":"set_modifiers","object":"cage","modifiers":[{"type":"subdivide","levels":2},{"type":"shrinkwrap","target":"ball","offset":0.02,"snap":"outside_surface"}]},{"op":"create_primitive","kind":"grid","name":"sheet","nx":8,"ny":8,"size_x":0.5,"size_y":0.5,"center":[0,0,1]},{"op":"add_modifier","object":"sheet","modifier":{"type":"shrinkwrap","target":"ball","mode":"project","axis":"z","negative":true,"offset":0.01,"snap":"above_surface"}},{"op":"add_modifier","object":"sheet","modifier":{"type":"wireframe","thickness":0.02,"boundary":true,"relative_thickness":true}},{"op":"create_primitive","kind":"cube","name":"frame","center":[3,0,0]},{"op":"set_modifiers","object":"frame","modifiers":[{"type":"subdivide","levels":1},{"type":"wireframe","thickness":0.05,"offset":0.3}]},{"op":"transform","object":"ball","target":"object","translate":[0.05,0,-0.02]}]"#;
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for name in ["cage", "sheet", "frame"] {
        let o = s.object(name).unwrap();
        let info = o.modifiers_info();
        assert!(
            info.stages.iter().all(|st| st.error.is_none() && st.warnings.is_empty()),
            "{name}: {:?}",
            info.stages
        );
        for x in s.preview_buffers(name, false).unwrap().positions {
            fnv(&mut h, &x.to_bits().to_le_bytes());
        }
    }
    h
}

/// Shrinkwrap projections along the vertex normals onto a target of 5,120
/// triangles (a radius-1 ico sphere at 5 subdivisions, moved off centre: over the
/// 2,048 at which its BVH builds in parallel): on_surface (no side tables
/// built), inside, outside and a culled outside_surface, from spheres
/// around and within it. FNV-1a 64 over the evaluated positions as f32
/// bits.
fn modifiers_wrap_project_hash() -> u64 {
    let batch = r#"[{"op":"create_primitive","kind":"ico_sphere","name":"ball","radius":1,"subdivisions":5},{"op":"transform","object":"ball","target":"object","translate":[0.05,0,-0.02]},{"op":"create_primitive","kind":"uv_sphere","name":"on","radius":1.5,"segments":48,"rings":24},{"op":"add_modifier","object":"on","modifier":{"type":"shrinkwrap","target":"ball","mode":"project","positive":false,"negative":true,"offset":0.01,"snap":"on_surface"}},{"op":"create_primitive","kind":"uv_sphere","name":"in","radius":1.3,"segments":32,"rings":16},{"op":"add_modifier","object":"in","modifier":{"type":"shrinkwrap","target":"ball","mode":"project","positive":true,"negative":true,"offset":0.05,"snap":"inside"}},{"op":"create_primitive","kind":"uv_sphere","name":"out","radius":0.6,"segments":32,"rings":16},{"op":"add_modifier","object":"out","modifier":{"type":"shrinkwrap","target":"ball","mode":"project","positive":true,"negative":false,"offset":0.05,"snap":"outside"}},{"op":"create_primitive","kind":"uv_sphere","name":"cull","radius":1.4,"segments":24,"rings":12},{"op":"add_modifier","object":"cull","modifier":{"type":"shrinkwrap","target":"ball","mode":"project","positive":false,"negative":true,"cull":"back","offset":0.02,"snap":"outside_surface"}}]"#;
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for name in ["on", "in", "out", "cull"] {
        let o = s.object(name).unwrap();
        let info = o.modifiers_info();
        assert!(
            info.stages.iter().all(|st| st.error.is_none()),
            "{name}: {:?}",
            info.stages
        );
        for x in s.preview_buffers(name, false).unwrap().positions {
            fnv(&mut h, &x.to_bits().to_le_bytes());
        }
    }
    h
}

/// Voxel remesh (overlapping balls and a holed cube, even, projected and
/// adaptive; live and as an op), a live decimate, and skins (live under
/// subdivide, and skin_mesh with its skeleton, weights included). FNV-1a 64
/// over the evaluated positions as f32 bits and the indices.
fn modifiers_remesh_hash() -> u64 {
    let batch = r#"[{"op":"create_primitive","kind":"ico_sphere","name":"a","radius":1,"subdivisions":3},{"op":"create_primitive","kind":"cube","name":"b","size":1.1,"center":[0.9,0.4,0.2]},{"op":"delete_faces","object":"b","faces":[2]},{"op":"join","objects":["a","b"]},{"op":"duplicate","object":"a","name":"p"},{"op":"duplicate","object":"a","name":"v"},{"op":"add_modifier","object":"a","modifier":{"type":"remesh","voxel_size":0.09}},{"op":"add_modifier","object":"a","modifier":{"type":"decimate","ratio":0.4}},{"op":"add_modifier","object":"v","modifier":{"type":"remesh","voxel_size":0.11,"adaptivity":0.4}},{"op":"remesh","object":"p","voxel_size":0.07,"project":true},{"op":"skin_mesh","name":"s","points":[[0,0,0],[0,1,0.1],[0.7,1.7,0],[-0.6,1.5,0.3],[0.1,0.9,1.2],[0.2,0.8,2]],"edges":[[0,1],[1,2],[1,3],[1,4],[4,5]],"radii":[0.2,0.18,0.1,0.12,0.15,0.05],"skeleton":"bones"},{"op":"create_primitive","kind":"cube","name":"t","size":0.3,"center":[4,0,0]},{"op":"add_modifier","object":"t","modifier":{"type":"skin","points":[[0,0,0],[1,0.2,0],[1.5,1,0.4]],"radius":0.14}},{"op":"add_modifier","object":"t","modifier":{"type":"subdivide","levels":1}}]"#;
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for name in ["a", "v", "p", "s", "t"] {
        let o = s.object(name).unwrap();
        let info = o.modifiers_info();
        assert!(info.stages.iter().all(|st| st.error.is_none()), "{name}: {:?}", info.stages);
        if let Some(w) = o.mesh.skin_weights() {
            for v in o.mesh.vertices() {
                for i in w.get(v.index()) {
                    fnv(&mut h, &u32::from(i.bone).to_le_bytes());
                    fnv(&mut h, &i.weight.to_bits().to_le_bytes());
                }
            }
        }
        let b = s.preview_buffers(name, false).unwrap();
        for x in &b.positions {
            fnv(&mut h, &x.to_bits().to_le_bytes());
        }
        for i in &b.indices {
            fnv(&mut h, &i.to_le_bytes());
        }
    }
    h
}

/// Simple deforms on a bar of 64 vertices a ring and 201 rings (12,864
/// vertices: the limit range is scanned in more than one run) whose limit
/// coordinate (z) starts at exactly -0.0: twist, bend about x with limits,
/// taper and stretch, each on a fresh copy. FNV-1a 64 over the positions
/// as f32 bits.
fn modifiers_deform_zero_hash() -> u64 {
    use meshforge::modifiers::{simple_deform, ModAxis, SimpleDeformMode, SimpleDeformParams};
    let (s, r) = (64usize, 200usize);
    let mut p = Vec::new();
    for k in 0..=r {
        let z = if k == 0 { -0.0f32 } else { 2.0 * k as f32 / r as f32 };
        for i in 0..s {
            let a = core::f32::consts::TAU * i as f32 / s as f32;
            p.push([0.25 * libm_free_cos(a), 0.25 * libm_free_sin(a), z]);
        }
    }
    let mut f: Vec<Vec<u32>> = Vec::new();
    for k in 0..r {
        for i in 0..s {
            let a = (k * s + i) as u32;
            let b = (k * s + (i + 1) % s) as u32;
            f.push(vec![a, b, b + s as u32, a + s as u32]);
        }
    }
    let bar = meshforge::Mesh::from_polygons(&p, &f).unwrap();
    assert_eq!(bar.positions()[0][2].to_bits(), (-0.0f32).to_bits());
    let cases = [
        SimpleDeformParams {
            axis: ModAxis::Z,
            ..SimpleDeformParams::new(SimpleDeformMode::Twist)
        },
        SimpleDeformParams {
            axis: ModAxis::X,
            limits: [0.0, 0.7],
            ..SimpleDeformParams::new(SimpleDeformMode::Bend)
        },
        SimpleDeformParams {
            axis: ModAxis::Z,
            ..SimpleDeformParams::new(SimpleDeformMode::Taper)
        },
        SimpleDeformParams {
            axis: ModAxis::Z,
            ..SimpleDeformParams::new(SimpleDeformMode::Stretch)
        },
    ];
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for c in &cases {
        let mut m = bar.clone();
        simple_deform(&mut m, c).unwrap();
        for q in m.positions() {
            for x in q {
                fnv(&mut h, &x.to_bits().to_le_bytes());
            }
        }
    }
    h
}

/// Curves: a Bezier tube with tilt, radii and a taper, a cyclic NURBS slab,
/// a filled plate with a hole, a profile along a Z-up poly line, a grid laid
/// along the Bezier curve by a live curve_deform (edited after adding), and
/// text on it. FNV-1a 64 over the evaluated positions and generated UVs as
/// f32 bits.
fn curves_hash() -> u64 {
    let batch = r#"[
{"op":"curve_create","name":"b","splines":[{"points":[[0,0,0],[1,2,0.5],[3,1,2],[4,-1,1]],"handles":["auto","auto","vector","auto"],"tilt_deg":[0,40,-30,200],"radius":[1,0.5,1.5,0],"resolution":9}]},
{"op":"curve_create","name":"taper","splines":[{"points":[[0,1,0],[1,0.3,0]]}]},
{"op":"curve_create","name":"n","splines":[{"type":"nurbs","cyclic":true,"order":4,"points":[[2,0,0],[1,2,1],[-1,2,0],[-2,0,-1],[0,-2,0.5]],"weights":[1,2,1,0.5,1],"resolution":7}]},
{"op":"curve_create","name":"z","twist":"z_up","splines":[{"type":"poly","points":[[0,0,0],[1,0,0.5],[1,1,1],[0,2,1]]}]},
{"op":"curve_create","name":"f","flat":true,"splines":[{"cyclic":true,"points":[[2,0,0],[0,2,0],[-2,0,0],[0,-2,0]]},{"cyclic":true,"points":[[0.7,0,0],[0,0.7,0],[-0.7,0,0],[0,-0.7,0]]}]},
{"op":"curve_to_mesh","object":"b","name":"m0","bevel_depth":0.2},
{"op":"curve_to_mesh","object":"b","name":"m1","bevel_depth":0.2,"extrude":0.1,"taper":"taper","taper_mode":"multiply"},
{"op":"curve_to_mesh","object":"n","name":"m2","bevel_depth":0.1,"bevel_resolution":2,"extrude":0.3},
{"op":"curve_to_mesh","object":"z","name":"m3","profile":[[-0.1,0],[0.1,0],[0,0.2]]},
{"op":"curve_to_mesh","object":"f","name":"m4","extrude":0.1,"bevel_depth":0.05,"bevel_resolution":1},
{"op":"create_primitive","kind":"grid","name":"m5","nx":40,"ny":6,"size_x":4,"size_y":0.5},
{"op":"add_modifier","object":"m5","modifier":{"type":"curve_deform","curve":"b","stretch":true,"bounds":true}},
{"op":"curve_edit","object":"b","points":[{"index":2,"offset":[0,0.5,0]}]},
{"op":"create_text","text":"Curve 8","name":"m6","size":0.4,"curve":"b"}]"#;
    curves_batch_hash(batch)
}

/// More curves: outlines that cross (in a plate, with holes that cross), a
/// Y-up road, NURBS with and without reached ends, free and aligned
/// handles, a profile object, a negative deform axis, and a deform and text
/// on a cyclic curve.
fn curves_more_hash() -> u64 {
    let batch = r#"[
{"op":"curve_create","name":"plate","flat":true,"splines":[{"cyclic":true,"points":[[3,0,0],[0,3,0],[-3,0,0],[0,-3,0]]},{"cyclic":true,"type":"poly","points":[[2,-1,0],[4,-1,0],[4,1,0],[2,1,0]]},{"cyclic":true,"points":[[1,0,0],[0,1,0],[-1,0,0],[0,-1,0]]},{"cyclic":true,"points":[[0,0.2,0],[-1,1.2,0],[-2,0.2,0],[-1,-0.8,0]]}]},
{"op":"curve_create","name":"y","twist":"y_up","splines":[{"points":[[0,0,0],[2,0.3,1],[4,0,-1]],"tilt_deg":[0,20,0]}]},
{"op":"curve_create","name":"open","splines":[{"type":"nurbs","points":[[0,0,0],[1,2,0],[3,2,1],[4,0,0],[5,-1,1]],"weights":[1,3,1,1,1]},{"type":"nurbs","endpoint":false,"order":3,"points":[[0,3,0],[1,5,0],[3,5,1],[4,3,0]]}]},
{"op":"curve_create","name":"h","splines":[{"points":[[0,0,0],[2,1,0],[4,0,1]],"handles":["free","aligned","free"],"left":[[-1,0,0],[1.2,1.5,0.1],[3,1,1]],"right":[[0.5,1,0],[2.5,0.2,0],[5,0,1]],"radius":[1,0.6,1.2]}]},
{"op":"curve_create","name":"sec","flat":true,"splines":[{"cyclic":true,"points":[[0.2,0,0],[0,0.3,0],[-0.2,0,0],[0,-0.1,0]]}]},
{"op":"curve_create","name":"ring","splines":[{"cyclic":true,"points":[[2,0,0],[0,2,0.5],[-2,0,0],[0,-2,-0.5]],"tilt_deg":[0,30,60,30]}]},
{"op":"curve_to_mesh","object":"plate","name":"m0","extrude":0.2,"bevel_depth":0.05,"bevel_resolution":1},
{"op":"curve_to_mesh","object":"y","name":"m1","extrude":0.3,"bevel_depth":0.02,"bevel_resolution":0},
{"op":"curve_to_mesh","object":"open","name":"m2","bevel_depth":0.1,"bevel_resolution":1},
{"op":"curve_to_mesh","object":"h","name":"m3","profile_object":"sec"},
{"op":"create_primitive","kind":"grid","name":"m4","nx":30,"ny":4,"size_x":3,"size_y":0.5},
{"op":"add_modifier","object":"m4","modifier":{"type":"curve_deform","curve":"h","axis":"-x"}},
{"op":"create_primitive","kind":"grid","name":"m5","nx":30,"ny":4,"size_x":3,"size_y":0.5},
{"op":"add_modifier","object":"m5","modifier":{"type":"curve_deform","curve":"ring"}},
{"op":"create_text","text":"Ring 8","name":"m6","size":0.4,"curve":"ring","curve_offset":-0.5}]"#;
    curves_batch_hash(batch)
}

/// FNV-1a 64 over the evaluated positions and UVs of `m0` to `m6`.
fn curves_batch_hash(batch: &str) -> u64 {
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for name in ["m0", "m1", "m2", "m3", "m4", "m5", "m6"] {
        let b = s.preview_buffers(name, true).unwrap();
        assert!(!b.positions.is_empty(), "{name}");
        for x in b.positions.iter().chain(b.uvs.iter().flatten()) {
            fnv(&mut h, &x.to_bits().to_le_bytes());
        }
    }
    h
}

/// Cross-section coordinates without platform trig: a fixed polynomial of `a`
/// (the bar only needs distinct, repeatable points).
fn libm_free_cos(a: f32) -> f32 {
    1.0 - a * a / 2.0 + a * a * a * a / 24.0
}
fn libm_free_sin(a: f32) -> f32 {
    a - a * a * a / 6.0
}

/// A 25x25 grid dropped onto a box and another hung from two corners
/// (`cloth_simulate`, trig-free inputs):
/// FNV-1a 64 over the cloth's positions as f32 bits. The solver uses libm
/// and IEEE operations only, so native, wasm32, rayon and no-rayon agree.
fn cloth_drape_hash() -> u64 {
    let batch = r#"[{"op":"create_primitive","kind":"grid","name":"cloth","nx":24,"ny":24,"size_x":1,"size_y":1,"center":[0,0,0.35]},{"op":"create_primitive","kind":"cube","name":"box","size":[0.5,0.5,0.5],"center":[0,0,0]},{"op":"cloth_simulate","object":"cloth","colliders":["box"],"frames":24,"until_rest":false,"gravity":[0,0,-9.81]},{"op":"create_primitive","kind":"grid","name":"hung","nx":24,"ny":24,"size_x":1,"size_y":1,"center":[2,0,1]},{"op":"cloth_simulate","object":"hung","pin":{"vertices":[0,24]},"frames":24,"until_rest":false,"gravity":[0,0,-9.81]}]"#;
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    // The drape, then a sheet hung from two corners (pins, long-range
    // attachments and their slack).
    for name in ["cloth", "hung"] {
        for x in s.preview_buffers(name, false).unwrap().positions {
            fnv(&mut h, &x.to_bits().to_le_bytes());
        }
    }
    h
}

/// A tall 9x61 strip dropped on end onto a floor with a slight sideways
/// pull, so it buckles and piles onto itself (`cloth_simulate` with
/// `self_collision`, trig-free inputs): FNV-1a 64 over its positions as f32
/// bits. With `self_collision` false the result differs (the contacts act).
fn cloth_self_hash_with(self_collision: bool) -> u64 {
    let batch = format!(
        r#"[{{"op":"create_primitive","kind":"grid","name":"strip","nx":8,"ny":60,"size_x":0.2,"size_y":1.5,"center":[0,0.76,0]}},{{"op":"create_primitive","kind":"cube","name":"floor","size":[2,0.2,2],"center":[0,-0.1,0]}},{{"op":"cloth_simulate","object":"strip","colliders":["floor"],"frames":36,"until_rest":false,"gravity":[0,-9.81,0.5],"self_collision":{self_collision}}}]"#
    );
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(&batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for x in s.preview_buffers("strip", false).unwrap().positions {
        fnv(&mut h, &x.to_bits().to_le_bytes());
    }
    h
}

/// A cape pinned to a box that turns and moves (`cloth_simulate` with
/// `collider_motion` and `pin_to`; trig-free inputs, the keys' rotations
/// through libm): moving-collider contact, plane velocities and surface-
/// bound pins. Native, wasm32, rayon and no-rayon agree.
fn cloth_moving_hash() -> u64 {
    let batch = r#"[{"op":"create_primitive","kind":"cube","name":"box","size":[0.5,0.5,0.5],"center":[0,0,0]},{"op":"create_primitive","kind":"grid","name":"cape","nx":16,"ny":16,"size_x":0.6,"size_y":0.6,"center":[0,-0.05,0.26]},{"op":"cloth_simulate","object":"cape","colliders":["box"],"pin":{"in_box":{"min":[-1,0.2,-1],"max":[1,1,1]},"domain":"vertices"},"pin_to":"box","collider_motion":[{"object":"box","keys":[{"frame":0},{"frame":4},{"frame":16,"rotate":[0,-60,10],"translate":[0.3,0.1,0]}]}],"frames":20,"until_rest":false}]"#;
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for x in s.preview_buffers("cape", false).unwrap().positions {
        fnv(&mut h, &x.to_bits().to_le_bytes());
    }
    h
}

/// Everyday edits through the command API (edit-a): a Catmull-Clark cube
/// tunnelled (`bridge` of two face blocks, cut rings), bisected with a
/// filled cap, then limited-dissolved; and a grid with a hole grid-filled,
/// another hole fan-filled, a vertex and some faces dissolved. FNV-1a 64
/// over both objects' flat preview buffers (positions, UVs, indices): no
/// trigonometry in any input, so native, wasm32, rayon and no-rayon agree.
fn edit_ops_hash() -> u64 {
    let batch = r#"[{"op":"create_primitive","kind":"cube","name":"c","size":2},{"op":"subdivide","object":"c","levels":2},{"op":"select","object":"c","select":{"in_box":{"min":[-0.4,-5,-0.4],"max":[0.4,5,0.4]}}},{"op":"bridge","object":"c","cuts":2},{"op":"bisect","object":"c","point":[0.1,0.05,0.07],"normal":[0.3,0.2,1],"clear_outer":true,"fill":true},{"op":"limited_dissolve","object":"c","angle_deg":5},{"op":"create_primitive","kind":"grid","name":"g","nx":8,"ny":8,"size_x":2,"size_y":2},{"op":"delete_faces","object":"g","faces":[18,19,26,27]},{"op":"delete_faces","object":"g","faces":[45,53]},{"op":"grid_fill","object":"g","loop_vertex":20,"span":2},{"op":"fill","object":"g","loops":[50],"mode":"fan"},{"op":"dissolve","object":"g","vertices":[11]},{"op":"dissolve","object":"g","faces":[6,7,14,15]}]"#;
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for name in ["c", "g"] {
        let b = s.preview_buffers(name, true).unwrap();
        for x in b.positions.iter().chain(b.uvs.iter().flatten()) {
            fnv(&mut h, &x.to_bits().to_le_bytes());
        }
        for i in b.indices {
            fnv(&mut h, &i.to_le_bytes());
        }
    }
    h
}

/// The default T-shirt (6000 vertices) on the armless dress form, through
/// the `garment` command: FNV-1a 64 over its positions as f32 bits. Unlike
/// the default form with arms (GARMENT_HASH), this shirt's creases cross
/// after the relaxation (76 pairs; at 1500 vertices none do), so the
/// untangle step moves it: its scans and
/// moves must agree across native, wasm32, rayon and no-rayon.
fn garment_armless_hash() -> u64 {
    let batch = r#"[{"op":"garment","kind":"dress_form","arms":false},{"op":"garment","kind":"tshirt","form":"dress_form"}]"#;
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for x in s.preview_buffers("tshirt", false).unwrap().positions {
        fnv(&mut h, &x.to_bits().to_le_bytes());
    }
    h
}

/// A T-shirt sewn from its pattern and settled on the dress form at rest
/// at its flat pattern (`cloth_simulate` with `rest_from_pattern` and a
/// seam angle): pattern rest lengths, flat isometric hinges and dihedral
/// seams. The garment's placement goes through libm, so native, wasm32,
/// rayon and no-rayon agree.
fn cloth_rest_hash() -> u64 {
    cloth_rest_hash_with("")
}

/// The same with the bending model picked by the start
/// (`bend_model_from: "start"`): hinges bent at the start stay dihedral.
fn cloth_rest_start_hash() -> u64 {
    cloth_rest_hash_with(r#","bend_model_from":"start""#)
}

fn cloth_rest_hash_with(extra: &str) -> u64 {
    let batch = format!(
        r#"[{{"op":"garment","kind":"dress_form"}},{{"op":"garment","kind":"tshirt","form":"dress_form","target_vertices":600}},{{"op":"cloth_simulate","object":"tshirt","colliders":["dress_form"],"pin":{{"tag":"shoulders"}},"rest_from_pattern":true,"seam_bend_deg":10,"frames":8,"substeps":8,"until_rest":false{extra}}}]"#
    );
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(&batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for x in s.preview_buffers("tshirt", false).unwrap().positions {
        fnv(&mut h, &x.to_bits().to_le_bytes());
    }
    h
}

/// A tall strip piling onto itself on a floor (as `cloth/self`, through
/// the Rust API) with the rest-state self-collision exclusion
/// (`SelfExclusion::Rest`), then `ClothSim::untangle`; and `untangle` on a
/// folded strip with a patch pushed through its lower half. FNV-1a 64 over
/// both results' positions as f32 bits and the crossings each left. The
/// inputs are trig-free; native, wasm32, rayon and no-rayon agree.
fn cloth_crease_hash() -> u64 {
    use meshforge::ops::cloth::{untangle, ClothCollider, ClothOptions, ClothSim, SelfExclusion, UntangleOptions};
    use meshforge::Mesh;
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut strip = Mesh::grid(8, 60, 0.2, 1.5);
    for p in strip.positions_mut() {
        p[1] += 0.76;
    }
    let mut floor = Mesh::cube(1.0);
    for p in floor.positions_mut() {
        *p = [p[0] * 2.0, p[1] * 0.2 - 0.1, p[2] * 2.0];
    }
    let col = ClothCollider::new(&floor).unwrap();
    let mut o = ClothOptions::default();
    o.self_collision = true;
    o.self_exclusion = SelfExclusion::Rest;
    o.gravity = [0.0, -9.81, 0.5];
    let mut sim = ClothSim::new(&strip, &[], &o).unwrap();
    for _ in 0..36 {
        sim.step_frame(&[&col]).unwrap();
    }
    let rep = sim.untangle(&strip, &[&col], &UntangleOptions::default()).unwrap();
    for p in sim.positions() {
        for c in p {
            fnv(&mut h, &c.to_bits().to_le_bytes());
        }
    }
    fnv(&mut h, &(rep.after as u64).to_le_bytes());
    // A 30 x 10 strip of 2 cm quads folded in half (the upper half off the
    // lower's grid lines), a 3 x 3 patch of the upper half pushed 1.5 cm
    // through the lower.
    let (nu, nv, e) = (30u32, 10u32, 0.02f32);
    let w = nu + 1;
    // `flat`: the fold before the push, the rest lengths.
    let (mut x, mut flat): (Vec<Point3>, Vec<Point3>) = (Vec::new(), Vec::new());
    for v in 0..=nv {
        for u in 0..=nu {
            let dent = (22..=24).contains(&u) && (4..=6).contains(&v);
            let p = if u <= 15 {
                [u as f32 * e, 0.0, v as f32 * e]
            } else {
                [(30 - u) as f32 * e + 0.0033, 0.04, v as f32 * e + 0.0071]
            };
            flat.push(p);
            x.push(if dent { [p[0], -0.015, p[2]] } else { p });
        }
    }
    let mut tris = Vec::new();
    for v in 0..nv {
        for u in 0..nu {
            let a = v * w + u;
            tris.push([a, a + 1, a + w + 1]);
            tris.push([a, a + w + 1, a + w]);
        }
    }
    let rep = untangle(&mut x, &tris, &[], Some(&flat), &[] as &[&ClothCollider], &UntangleOptions::default()).unwrap();
    assert!(rep.before > 0, "the folded strip does not start crossed");
    for p in &x {
        for c in p {
            fnv(&mut h, &c.to_bits().to_le_bytes());
        }
    }
    fnv(&mut h, &(rep.after as u64).to_le_bytes());
    h
}

/// Shading commands on a subdivided cube (no trig in the input): auto
/// smooth, part flipped and recalculated, weighted normals kept at sharp
/// edges, and normals transferred onto a second cube from the first.
/// Hashes both objects' positions and corner normals.
fn shading_normals_hash() -> u64 {
    let batch = r#"[{"op":"create_primitive","kind":"cube","name":"a"},{"op":"subdivide","object":"a","levels":2},{"op":"shade_auto_smooth","object":"a","angle_deg":40},{"op":"flip_normals","object":"a","faces":[1,7,20,33]},{"op":"recalculate_normals","object":"a"},{"op":"weighted_normals","object":"a","mode":"face_area_angle","weight":70,"keep_sharp":true},{"op":"create_primitive","kind":"cube","name":"b","size":1.5},{"op":"subdivide","object":"b","levels":1},{"op":"set_normals","object":"b","from_object":"a"}]"#;
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for name in ["a", "b"] {
        let m = &s.object(name).unwrap().mesh;
        for v in m.vertices() {
            for c in m.position(v) {
                fnv(&mut h, &c.to_bits().to_le_bytes());
            }
        }
        let n = m
            .attr(meshforge::attr::AttrDomain::Corner, meshforge::attr::NORMAL)
            .and_then(|a| a.as_vec3())
            .expect("custom normals");
        for f in m.faces() {
            for e in m.face_halfedges(f) {
                for c in n[e.index()] {
                    fnv(&mut h, &c.to_bits().to_le_bytes());
                }
            }
        }
    }
    h
}

/// Shading state with both kinds of hard edge on a subdivided cube (no trig
/// in the input): edges sharper than 10 degrees marked sharp and five faces
/// flat, then the per-corner normals the object shows
/// (`ops::effective_normals`: smooth fans between hard edges, flat faces
/// flat), which take the parallel fan walk with rayon and the serial
/// union-find without.
fn shading_hard_hash() -> u64 {
    let batch = r#"[{"op":"create_primitive","kind":"cube","name":"c","size":1.2},{"op":"subdivide","object":"c","levels":2},{"op":"mark_sharp","object":"c","angle_deg":10},{"op":"shade_flat","object":"c","faces":[0,5,9,14,40]}]"#;
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let m = &s.object("c").unwrap().mesh;
    assert!(m.num_sharp() > 0, "sharp edges");
    let n = meshforge::ops::effective_normals(m);
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for f in m.faces() {
        for e in m.face_halfedges(f) {
            for c in n[e.index()] {
                fnv(&mut h, &c.to_bits().to_le_bytes());
            }
        }
    }
    h
}

fn cloth_self_hash() -> u64 {
    cloth_self_hash_with(true)
}

/// Shape keys and an action (`keyframe`, `sample_action`): the leg of
/// `pose/leg` keyed with cubic joint rotations and a translation, and a
/// trig-free grid with a mirrored shape key and a cubic object transform,
/// sampled between keys. FNV-1a 64 over both previews as f32 bits. Slerp
/// and Euler use libm, so native and wasm32 agree.
fn anim_sample_hash() -> u64 {
    const LEG_OBJ: &str = include_str!("../..//testdata/synth/arm.obj");
    fn b64(data: &[u8]) -> String {
        const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut s = String::new();
        for c in data.chunks(3) {
            let n = ((c[0] as u32) << 16)
                | ((*c.get(1).unwrap_or(&0) as u32) << 8)
                | *c.get(2).unwrap_or(&0) as u32;
            for k in 0..4 {
                if k <= c.len() {
                    s.push(A[((n >> (18 - 6 * k)) & 63) as usize] as char);
                } else {
                    s.push('=');
                }
            }
        }
        s
    }
    let batch = format!(
        r#"[{{"op":"import_obj","name":"leg","data":"{}"}},{{"op":"auto_weights","objects":["leg"],"skeleton":"rig","joints":[{{"name":"hip","head":[0,0,0]}},{{"name":"knee","parent":"hip","head":[0,1,0],"tail":[0,2,0]}}]}},{{"op":"keyframe","action":"a","skeleton":"rig","time":0,"interpolation":"cubic","joints":{{"knee":{{"euler":[0,0,0]}},"hip":{{"translation":[0,0,0]}}}}}},{{"op":"keyframe","action":"a","skeleton":"rig","time":0.5,"joints":{{"knee":{{"euler":[50,10,0]}},"hip":{{"translation":[0,0.1,0.05]}}}}}},{{"op":"keyframe","action":"a","skeleton":"rig","time":1,"joints":{{"knee":{{"euler":[90,0,-20]}},"hip":{{"translation":[0,0,0]}}}}}},{{"op":"create_primitive","kind":"grid","name":"g","nx":16,"ny":16,"size_x":2,"size_y":1}},{{"op":"duplicate","object":"g","name":"g2"}},{{"op":"transform","object":"g2","vertices":[0,1,2,3,20,21,40,41],"translate":[0.1,0.05,0.3]}},{{"op":"shape_key_add","object":"g","name":"k","from_object":"g2"}},{{"op":"shape_key_mirror","object":"g","name":"k","new_name":"m"}},{{"op":"keyframe","action":"a","object":"g","time":0,"interpolation":"cubic","shape_keys":{{"k":0,"m":1}},"transform":{{"euler":[0,0,0],"translation":[0,0,0]}}}},{{"op":"keyframe","action":"a","object":"g","time":1,"shape_keys":{{"k":1,"m":0.25}},"transform":{{"euler":[20,70,10],"translation":[1,0,0]}}}},{{"op":"sample_action","action":"a","time":0.37}}]"#,
        b64(LEG_OBJ.as_bytes())
    );
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(&batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for o in ["leg", "g"] {
        for x in s.preview_buffers(o, false).unwrap().positions {
            fnv(&mut h, &x.to_bits().to_le_bytes());
        }
    }
    h
}

/// Scatter on a noisy surface: Poisson-disk points with align, tilt, spin
/// and scale ranges, and the copies as one real mesh. FNV-1a 64 over the
/// transforms and the mesh's positions as f32 bits.
fn scene_scatter_hash() -> u64 {
    use meshforge::ops::scatter::{scatter, ScatterOptions};
    use meshforge::scene_graph::{replicate, Affine};
    let mut ball = meshforge::Mesh::ico_sphere(2.0, 4);
    // Its own normals: computed smooth ones differ between native and wasm32
    // in the last bit (the angle weights use the platform's atan2).
    let mut n = Vec::new();
    for h in 0..2 * ball.num_edges() as u32 {
        let v = ball.from_vertex(meshforge::HalfEdgeId::new(h));
        n.push(ball.position(v).map(|x| x / 2.0));
    }
    ball.set_attr(
        meshforge::attr::AttrDomain::Corner,
        meshforge::attr::NORMAL,
        meshforge::attr::AttrData::Vec3(n),
    )
    .unwrap();
    let rock = meshforge::Mesh::ico_sphere(0.1, 1);
    let place = meshforge::strands::DistributeOptions {
        density: 60.0,
        min_distance: 0.15,
        seed: 3,
        ..Default::default()
    };
    let o = ScatterOptions {
        align_normal: 0.7,
        tilt_deg: [0.0, 20.0],
        scale: [0.5, 2.0],
        offset: 0.01,
        ..Default::default()
    };
    let pts = scatter(&ball, &place, &o).unwrap();
    assert!(pts.len() > 500, "{} copies", pts.len());
    let xs: Vec<Affine> = pts.iter().map(|p| Affine::from_trs(&p.trs)).collect();
    let real = replicate(&rock, &xs).unwrap();
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for p in &pts {
        for x in p.trs.translation.iter().chain(&p.trs.rotation).chain(&p.trs.scale) {
            fnv(&mut h, &x.to_bits().to_le_bytes());
        }
    }
    for x in real.positions().iter().flatten() {
        fnv(&mut h, &x.to_bits().to_le_bytes());
    }
    h
}

pub fn run() {
    // Synthetic, so it runs without testdata/cc0.
    println!("    (\"pose/leg\", 0x{:016x}),", pose_leg_hash());
    println!("    (\"anim/sample\", 0x{:016x}),", anim_sample_hash());
    println!("    (\"rig/weights\", 0x{:016x}),", rig_weights_hash());
    println!(
        "    (\"rig/constraints\", 0x{:016x}),",
        rig_constraints_hash()
    );
    println!(
        "    (\"rig/weights_mirror\", 0x{:016x}),",
        rig_weights_mirror_hash()
    );
    println!("    (\"rig/weights_swap\", 0x{:016x}),", rig_weights_swap_hash());
    println!("    (\"hair/fur\", 0x{:016x}),", hair_fur_hash());
    println!("    (\"cloth/drape\", 0x{:016x}),", cloth_drape_hash());
    println!("    (\"cloth/self\", 0x{:016x}),", cloth_self_hash());
    println!("    (\"cloth/moving\", 0x{:016x}),", cloth_moving_hash());
    println!("    (\"cloth/rest\", 0x{:016x}),", cloth_rest_hash());
    println!("    (\"cloth/rest_start\", 0x{:016x}),", cloth_rest_start_hash());
    println!("    (\"cloth/crease\", 0x{:016x}),", cloth_crease_hash());
    println!("    (\"garment/armless\", 0x{:016x}),", garment_armless_hash());
    println!("    (\"edit/ops\", 0x{:016x}),", edit_ops_hash());
    println!("    (\"shading/normals\", 0x{:016x}),", shading_normals_hash());
    println!("    (\"shading/hard\", 0x{:016x}),", shading_hard_hash());
    println!("    (\"edit/wave2\", 0x{:016x}),", edit_wave2_hash());
    println!("    (\"edit/wave6\", 0x{:016x}),", edit_wave6_hash());
    println!("    (\"edit/knife\", 0x{:016x}),", edit_knife_hash());
    println!("    (\"modifiers/boolean\", 0x{:016x}),", modifiers_boolean_hash());
    println!("    (\"modifiers/weld\", 0x{:016x}),", modifiers_weld_hash());
    println!("    (\"modifiers/deform\", 0x{:016x}),", modifiers_deform_hash());
    println!("    (\"modifiers/wrap\", 0x{:016x}),", modifiers_wrap_hash());
    println!("    (\"modifiers/wrap_project\", 0x{:016x}),", modifiers_wrap_project_hash());
    println!("    (\"modifiers/remesh\", 0x{:016x}),", modifiers_remesh_hash());
    println!("    (\"modifiers/deform_zero\", 0x{:016x}),", modifiers_deform_zero_hash());
    println!("    (\"curves/ops\", 0x{:016x}),", curves_hash());
    println!("    (\"curves/more\", 0x{:016x}),", curves_more_hash());
    println!("    (\"scene/scatter\", 0x{:016x}),", scene_scatter_hash());
    let Some(d) = dir() else {
        println!("SKIP: testdata/cc0 not found");
        return;
    };
    let rd = |f: &str| std::fs::read_to_string(d.join(f)).unwrap();
    let skel = load_skeleton(&rd("skeleton.txt"));
    let mut game: Option<(Vec<Point3>, Vec<u32>, Vec<Influences4>)> = None;
    let mut game_hlab: Option<Vec<Influences4>> = None;
    for tier in ["phone", "game", "full"] {
        let (p, i) = load_obj(&rd(&format!("body_{tier}.obj")));
        let mesh = TriMeshRef::new(&p, &i);
        let out = auto_weights_with(&mesh, &skel, &AutoWeightsOptions::default()).unwrap();
        println!("    (\"cc0/{tier}\", 0x{:016x}),", hash_out(&out));
        let hl = auto_weights_with(&mesh, &skel, &AutoWeightsOptions::hlab()).unwrap();
        println!("    (\"cc0/{tier}/hlab\", 0x{:016x}),", hash_out(&hl));
        let c = auto_weights_with(&mesh, &skel, &AutoWeightsOptions::for_correctives_runtime()).unwrap();
        println!("    (\"cc0/{tier}/correctives\", 0x{:016x}),", hash_out(&c));
        if tier == "game" {
            let o = AutoWeightsOptions {
                shoulder_style: ShoulderStyle::Hlab,
                ..AutoWeightsOptions::hlab()
            };
            let h = hash_out(&auto_weights_with(&mesh, &skel, &o).unwrap());
            println!("    (\"cc0/game/hlab-shoulder\", 0x{h:016x}),");
            game = Some((p.clone(), i.clone(), out.weights));
            game_hlab = Some(hl.weights.clone());
        }
    }
    let (bp, bi, bw) = game.unwrap();
    for g in ["shorts", "top"] {
        let (gp, gi) = load_obj(&rd(&format!("{g}.obj")));
        let src = SkinnedMeshRef {
            mesh: TriMeshRef::new(&bp, &bi),
            weights: &bw,
        };
        let out = transfer_weights_with(&src, &TriMeshRef::new(&gp, &gi), &TransferOptions::default())
            .unwrap();
        println!("    (\"cc0/transfer/{g}\", 0x{:016x}),", hash_out(&out));
    }
    let bh = game_hlab.unwrap();
    for g in ["shorts", "top"] {
        let (gp, gi) = load_obj(&rd(&format!("{g}.obj")));
        let src = SkinnedMeshRef {
            mesh: TriMeshRef::new(&bp, &bi),
            weights: &bh,
        };
        let out = transfer_weights_with(&src, &TriMeshRef::new(&gp, &gi), &TransferOptions::default())
            .unwrap();
        println!("    (\"cc0/transfer/{g}/hlab\", 0x{:016x}),", hash_out(&out));
    }
}
