//! Determinism gate (hlab: a fresh build must be byte-identical to the
//! preset GLB, and threading must change no byte).
//!
//! `auto_weights_with` and `transfer_weights_with` are hashed (FNV-1a 64 over
//! every joint index and every weight's f32 bits, plus the 8-wide rows when
//! present) on the CC0 MakeHuman body (phone, game, full; the default and
//! `AutoWeightsOptions::for_correctives_runtime()`), the CC0 base-layer
//! garments (shorts, top) transferred from it, and synthetic meshes. The hash
//! is compared
//!
//! - across repeated runs,
//! - across rayon thread pools of 1, 2, 4 and 8 threads in one process
//!   (`ThreadPoolBuilder::install`, only with the `rayon` feature),
//! - against the constants below, so the same constants must come out with
//!   `--no-default-features --features weights` (rayon off) and with
//!   `--features rayon`.
//!
//! The constants are per target family: native (aarch64 / x86_64) and wasm32
//! differ in the last bits (see `docs/auto-weights-design.md` §13), and each
//! target is deterministic on its own. A change to the constants must be
//! deliberate: rerun with `MESHFORGE_PRINT_HASHES=1 -- --nocapture` and paste.
//!
//! Numeric only: nothing here renders or exports the (nude) CC0 body.
#![allow(clippy::needless_range_loop)]

mod common;
use common::*;
use meshforge::weights::{
    auto_weights_with, transfer_weights_with, AutoWeightsOptions, Influences4, ShoulderStyle,
    SkinnedMeshRef, TransferOptions, TriMeshRef, WeightsOutput,
};
use meshforge::{Point3, Skeleton};

fn fnv(h: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *h ^= b as u64;
        *h = h.wrapping_mul(0x100_0000_01b3);
    }
}

/// FNV-1a 64 over every row: joints (u16 LE) then weights (f32 bits LE),
/// then the 8-wide rows if any.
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

fn hash_rows(h: &mut u64, rows: &[Influences4]) {
    for (j, w) in rows {
        for k in 0..4 {
            fnv(h, &j[k].to_le_bytes());
            fnv(h, &w[k].to_bits().to_le_bytes());
        }
    }
}

struct Case {
    name: String,
    run: Box<dyn Fn() -> u64 + Send + Sync>,
}

fn cc0_present() -> bool {
    cc0_dir().join("body_phone.obj").exists()
}

fn auto_case(name: &str, p: Vec<Point3>, t: Vec<[u32; 3]>, s: Skeleton, o: AutoWeightsOptions) -> Case {
    Case {
        name: name.to_string(),
        run: Box::new(move || {
            let idx = flat(&t);
            let out = auto_weights_with(&TriMeshRef::new(&p, &idx), &s, &o).unwrap();
            hash_out(&out)
        }),
    }
}

/// The synthetic leg of `src/command/tests_pose.rs` (`pose_hash_batch`):
/// `testdata/synth/arm.obj` weighted to a hip and a knee and posed. FNV-1a
/// 64 over the posed positions (`preview_buffers`, smooth) as f32 bits.
/// The pose uses libm trigonometry, so native and wasm32 agree.
#[cfg(feature = "command")]
fn pose_leg_hash() -> u64 {
    const LEG_OBJ: &str = include_str!("../../..//testdata/synth/arm.obj");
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
#[cfg(feature = "command")]
fn rig_weights_hash() -> u64 {
    const LEG_OBJ: &str = include_str!("../../..//testdata/synth/arm.obj");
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

/// Shape keys and an action (`keyframe`, `sample_action`): the leg of
/// `pose/leg` keyed with cubic joint rotations and a translation, and a
/// trig-free grid with a mirrored shape key and a cubic object transform,
/// sampled between keys. FNV-1a 64 over both previews as f32 bits. Slerp
/// and Euler use libm, so native and wasm32 agree.
#[cfg(feature = "command")]
fn anim_sample_hash() -> u64 {
    const LEG_OBJ: &str = include_str!("../../..//testdata/synth/arm.obj");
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

#[cfg(feature = "command")]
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

#[cfg(feature = "command")]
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

#[cfg(all(feature = "command", feature = "boolean"))]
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
#[cfg(feature = "command")]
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

#[cfg(feature = "command")]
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
#[cfg(feature = "command")]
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
            info.stages
                .iter()
                .all(|st| st.error.is_none() && st.warnings.is_empty()),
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
#[cfg(feature = "command")]
fn modifiers_wrap_project_hash() -> u64 {
    let batch = r#"[{"op":"create_primitive","kind":"ico_sphere","name":"ball","radius":1,"subdivisions":5},{"op":"transform","object":"ball","target":"object","translate":[0.05,0,-0.02]},{"op":"create_primitive","kind":"uv_sphere","name":"on","radius":1.5,"segments":48,"rings":24},{"op":"add_modifier","object":"on","modifier":{"type":"shrinkwrap","target":"ball","mode":"project","positive":false,"negative":true,"offset":0.01,"snap":"on_surface"}},{"op":"create_primitive","kind":"uv_sphere","name":"in","radius":1.3,"segments":32,"rings":16},{"op":"add_modifier","object":"in","modifier":{"type":"shrinkwrap","target":"ball","mode":"project","positive":true,"negative":true,"offset":0.05,"snap":"inside"}},{"op":"create_primitive","kind":"uv_sphere","name":"out","radius":0.6,"segments":32,"rings":16},{"op":"add_modifier","object":"out","modifier":{"type":"shrinkwrap","target":"ball","mode":"project","positive":true,"negative":false,"offset":0.05,"snap":"outside"}},{"op":"create_primitive","kind":"uv_sphere","name":"cull","radius":1.4,"segments":24,"rings":12},{"op":"add_modifier","object":"cull","modifier":{"type":"shrinkwrap","target":"ball","mode":"project","positive":false,"negative":true,"cull":"back","offset":0.02,"snap":"outside_surface"}}]"#;
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    // The target must stay over the parallel BVH threshold (2,048).
    assert!(s.object("ball").unwrap().mesh.num_faces() >= 2048);
    // "out" (radius 0.6, inside the radius-1 target) must really be
    // projected outwards onto it, not left where it was.
    let far = s
        .preview_buffers("out", false)
        .unwrap()
        .positions
        .chunks(3)
        .map(|p| ((p[0] - 0.05).powi(2) + p[1].powi(2) + (p[2] + 0.02).powi(2)).sqrt())
        .fold(0.0f32, f32::max);
    assert!(far > 0.9, "out: the projection moved nothing ({far})");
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

/// One animal of each species, with dials off their defaults.
#[cfg(all(feature = "decimate", feature = "uv", feature = "weights", feature = "png"))]
fn animals_mixed(version: u32) -> Vec<meshforge::ops::creature::AnimalSpec> {
    use meshforge::ops::creature::{AnimalSpec, CoatPattern, Species};
    let pats = [CoatPattern::Patches, CoatPattern::Spots, CoatPattern::Socks, CoatPattern::Belly];
    let one = |(i, &sp): (usize, &Species)| {
        let mut s = AnimalSpec::new(sp);
        s.version = version;
        s.seed = 7 + i as u32;
        s.pattern = Some(pats[i]);
        s.leg_length = 0.2 + 0.2 * i as f32;
        s.girth = 0.9 - 0.2 * i as f32;
        s
    };
    Species::ALL.iter().enumerate().map(one).collect()
}

/// The dog, the cat and the fox as they come.
#[cfg(all(feature = "decimate", feature = "uv", feature = "weights", feature = "png"))]
fn animals_plain(version: u32) -> Vec<meshforge::ops::creature::AnimalSpec> {
    use meshforge::ops::creature::{AnimalSpec, Species};
    let one = |&sp: &Species| {
        let mut s = AnimalSpec::new(sp);
        s.version = version;
        s
    };
    Species::ALL.iter().map(one).collect()
}

/// Version 1 as it comes, and once per species far from that.
#[cfg(all(feature = "decimate", feature = "uv", feature = "weights", feature = "png"))]
fn animals_070() -> Vec<meshforge::ops::creature::AnimalSpec> {
    use meshforge::ops::creature::{CoatPattern, EarShape};
    let mut all = animals_plain(1);
    let [mut dog, mut cat, mut fox] = [0, 1, 2].map(|i| all[i].clone());
    dog.leg_length = 0.0;
    dog.girth = 1.0;
    dog.muzzle_length = 1.0;
    dog.ear_shape = Some(EarShape::Pointed);
    dog.pattern = Some(CoatPattern::Patches);
    dog.seed = 7;
    cat.eye_size = 1.5;
    cat.ear_shape = Some(EarShape::Floppy);
    cat.pattern = Some(CoatPattern::Spots);
    cat.seed = 3;
    cat.tail_curl = Some(1.0);
    fox.chest_depth = 0.0;
    fox.neck_length = 1.0;
    fox.ear_shape = Some(EarShape::Round);
    fox.pattern = Some(CoatPattern::Saddle);
    fox.height = Some(0.9);
    all.extend([dog, cat, fox]);
    all
}

/// Animals with their hidden far versions: positions, normals and UVs,
/// weights and both clips' keys as bits, and the texture PNG's bytes.
/// FNV-1a 64.
#[cfg(all(feature = "decimate", feature = "uv", feature = "weights", feature = "png"))]
fn animal_hash(specs: &[meshforge::ops::creature::AnimalSpec]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut eat = |b: &[u8]| {
        for &x in b {
            h = (h ^ x as u64).wrapping_mul(0x100_0000_01b3);
        }
    };
    for s in specs {
        let o = meshforge::ops::creature::animal(s).unwrap();
        for m in [&o.mesh, &o.far] {
            for p in m.positions().iter().flatten() {
                eat(&p.to_bits().to_le_bytes());
            }
            for (name, w) in [("normal", 3), ("uv0", 2)] {
                let a = m.attr(meshforge::AttrDomain::Corner, name).unwrap();
                let v: Vec<f32> = if w == 3 {
                    a.as_vec3().unwrap().concat()
                } else {
                    a.as_vec2().unwrap().concat()
                };
                for x in v {
                    eat(&x.to_bits().to_le_bytes());
                }
            }
            for (_, inf) in m.skin_weights().unwrap().iter() {
                for k in inf {
                    eat(&k.bone.to_le_bytes());
                    eat(&k.weight.to_bits().to_le_bytes());
                }
            }
        }
        for c in o.actions.iter().flat_map(|a| &a.channels) {
            for x in c.curve.times.iter().chain(&c.curve.values) {
                eat(&x.to_bits().to_le_bytes());
            }
        }
        eat(&o.texture_png);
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
    // in the last bit (the angle weights use the platform's acos).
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

/// Adds an asset: positions, corner colours, UVs, normals, and which
/// material and tags each face has.
fn asset_hash(h: &mut u64, o: &meshforge::ops::AssetOutput) {
    use meshforge::attr::AttrDomain;
    let mut f32s = |x: &[f32]| {
        for x in x {
            fnv(h, &x.to_bits().to_le_bytes());
        }
    };
    f32s(o.mesh.positions().as_flattened());
    if let Some(c) = o.mesh.attr(AttrDomain::Corner, "color0") {
        f32s(c.as_vec4().unwrap().as_flattened());
    }
    let uv = o.mesh.attr(AttrDomain::Corner, "uv0").unwrap();
    f32s(uv.as_vec2().unwrap().as_flattened());
    if let Some(n) = o.mesh.attr(AttrDomain::Corner, "normal") {
        f32s(n.as_vec3().unwrap().as_flattened());
    }
    fnv(h, &o.face_material);
    for t in &o.face_tags {
        fnv(h, &t.to_le_bytes());
    }
}

/// The tree a narrow box gets, whose crown is built another way: textured,
/// solid-leaved and flat, two seeds.
fn asset_narrow_tree_hash() -> u64 {
    use meshforge::ops::{asset, AssetKind, AssetParams};
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for seed in [None, Some(5)] {
        for (textured, solid_leaves) in [(true, false), (true, true), (false, false)] {
            let p = AssetParams {
                size: Some([2.0, 4.0, 2.0]),
                seed,
                textured,
                solid_leaves,
                ..AssetParams::default()
            };
            asset_hash(&mut h, &asset(AssetKind::Tree, &p).unwrap());
        }
    }
    h
}

/// Every asset kind (and tree shape), textured, solid-leaved and flat, and
/// the ones that take a seed with a second one: positions, corner colours,
/// UVs, normals, and which material and tags each face has.
/// The looks of 0.7.0: session files need them, so the value never changes.
fn asset_kinds_hash() -> u64 {
    use meshforge::ops::asset::asset_070 as asset;
    use meshforge::ops::{AssetKind, AssetParams, AssetShape};
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut cases: Vec<(AssetKind, Option<AssetShape>)> =
        AssetKind::ALL.iter().map(|&k| (k, None)).collect();
    cases.push((AssetKind::Tree, Some(AssetShape::Cone)));
    cases.push((AssetKind::Tree, Some(AssetShape::Palm)));
    for (kind, shape) in cases {
        let seeds: &[Option<u32>] = match kind {
            AssetKind::Tree | AssetKind::Rock | AssetKind::MarketStall | AssetKind::Well => {
                &[None, Some(5)]
            }
            _ => &[None],
        };
        for &seed in seeds {
            for (textured, solid_leaves) in [(true, false), (true, true), (false, false)] {
                let p = AssetParams {
                    shape,
                    seed,
                    textured,
                    solid_leaves,
                    ..AssetParams::default()
                };
                asset_hash(&mut h, &asset(kind, &p).unwrap());
            }
        }
    }
    h
}

/// Vehicles near and far, at the default sliders and at both ends with
/// every optional part: positions, normals, UVs, colours, faces, materials
/// and tags, and the painted pictures.
fn vehicle_hash() -> u64 {
    use meshforge::ops::{vehicle, vehicle_atlas, vehicle_metal, VehicleParams, VehicleStyle};
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for style in VehicleStyle::ALL {
        for (k, on) in [([1.0f32; 3], false), ([0.75, 1.4, 2.5], true), ([1.35, 0.7, 0.7], true)] {
            for far in [false, true] {
                let p = VehicleParams {
                    style,
                    wheel_size: k[0],
                    cabin_height: k[1],
                    ride_height: k[2],
                    seed: u32::from(far) + u32::from(on),
                    roof_rack: on,
                    spoiler: on,
                    spare_wheel: on,
                    far,
                    ..VehicleParams::default()
                };
                for o in vehicle(&p).unwrap() {
                    let lists = [&o.normals, &o.colors];
                    let all = o.positions.iter().chain(lists.into_iter().flatten().flatten());
                    for x in all.flatten().chain(o.uvs.iter().flatten().flatten()) {
                        fnv(&mut h, &x.to_bits().to_le_bytes());
                    }
                    for v in o.faces.iter().flatten() {
                        fnv(&mut h, &v.to_le_bytes());
                    }
                    fnv(&mut h, &o.face_tag);
                    for m in &o.materials {
                        fnv(&mut h, &[*m as u8]);
                    }
                }
                fnv(&mut h, vehicle_atlas(&p).unwrap().as_flattened());
            }
        }
    }
    fnv(&mut h, vehicle_metal().as_flattened());
    h
}

/// The version for a distance of every kind that has one, textured and flat,
/// and of the shapes that are built another way, in the looks of 0.7.0.
fn asset_far_hash() -> u64 {
    use meshforge::ops::asset::asset_070 as asset;
    use meshforge::ops::{AssetKind, AssetParams, AssetShape, RoofStyle};
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let far = AssetParams {
        far: true,
        ..AssetParams::default()
    };
    let kinds = AssetKind::ALL.into_iter();
    // (Axe and rock had none in 0.7.0.)
    let not = [AssetKind::Tree, AssetKind::Axe, AssetKind::Rock];
    let kinds = kinds.filter(|k| k.fields().contains(&"far") && !not.contains(k));
    let mut cases: Vec<(AssetKind, AssetParams)> = kinds.map(|k| (k, far.clone())).collect();
    let mut add = |k: AssetKind, p: AssetParams| cases.push((k, p));
    for shape in [Some(AssetShape::Rect), Some(AssetShape::Heater)] {
        add(AssetKind::Shield, AssetParams { shape, ..far.clone() });
    }
    for crowns in [None, Some(8)] {
        let shape = Some(AssetShape::Palm);
        add(AssetKind::Tree, AssetParams { shape, crowns, ..far.clone() });
    }
    add(AssetKind::Bridge, AssetParams { arch: Some(0.0), ..far.clone() });
    let round = Some(AssetShape::Round);
    add(AssetKind::Table, AssetParams { shape: round, ..far.clone() });
    add(AssetKind::Fence, AssetParams { panels: Some(9), ..far.clone() });
    add(AssetKind::TreasureChest, AssetParams { open: Some(80.0), ..far.clone() });
    for roof in [Some(RoofStyle::Hip), Some(RoofStyle::Flat)] {
        add(AssetKind::House, AssetParams { roof, windows: Some(6), ..far.clone() });
    }
    add(AssetKind::Well, AssetParams { seed: Some(5), ..far.clone() });
    for (kind, p) in cases {
        for textured in [true, false] {
            let p = AssetParams { textured, ..p.clone() };
            asset_hash(&mut h, &asset(kind, &p).unwrap());
        }
    }
    h
}

/// The seven kinds remade for 0.8.0 in their looks of 0.7.0, with the fields
/// that `asset_kinds_hash` leaves at their defaults. Measured in the released
/// 0.7.0 with `asset` for `asset_070`.
fn asset_fields_070_hash() -> u64 {
    use meshforge::ops::asset::asset_070 as asset;
    use meshforge::ops::{AssetKind, AssetParams};
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let d = AssetParams::default;
    let size = Some([0.6, 0.9, 0.5]);
    let mut cases = vec![
        (AssetKind::Axe, AssetParams { double: Some(true), ..d() }),
        (AssetKind::Rock, AssetParams { pieces: Some(4), seed: Some(9), size, ..d() }),
        (AssetKind::Lantern, AssetParams { size, center: [1.0, 0.5, -2.0], rotate_deg: 30.0, ..d() }),
        (AssetKind::Sword, AssetParams { segments: Some(7), size, ..d() }),
        (AssetKind::PotionBottle, AssetParams { fill: Some(0.0), ..d() }),
        (AssetKind::PotionBottle, AssetParams { fill: Some(0.2), segments: Some(13), ..d() }),
        (AssetKind::PotionBottle, AssetParams { fill: Some(1.0), ..d() }),
    ];
    for far in [false, true] {
        for rails in [Some(true), Some(false)] {
            for steps in [2, 5, 40] {
                cases.push((AssetKind::Staircase, AssetParams { steps: Some(steps), rails, far, ..d() }));
            }
            for arch in [0.0, 0.8] {
                cases.push((AssetKind::Bridge, AssetParams { arch: Some(arch), rails, far, ..d() }));
            }
        }
    }
    for (kind, p) in cases {
        for textured in [true, false] {
            asset_hash(&mut h, &asset(kind, &AssetParams { textured, ..p.clone() }).unwrap());
        }
    }
    h
}

/// The kinds that look different since 0.8.0, near and (where they have one)
/// far, textured and flat, with their fields.
fn asset_remade_hash() -> u64 {
    use meshforge::ops::{asset, AssetKind, AssetParams};
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let d = AssetParams::default;
    let cases = [
        (
            AssetKind::Staircase,
            vec![
                d(),
                AssetParams { steps: Some(5), rails: Some(false), ..d() },
                // Posts thicker than the treads are deep.
                AssetParams { steps: Some(40), size: Some([1.0; 3]), ..d() },
            ],
        ),
        (
            AssetKind::Bridge,
            vec![
                d(),
                AssetParams { arch: Some(0.0), ..d() },
                AssetParams { arch: Some(0.8), rails: Some(false), ..d() },
            ],
        ),
        (
            AssetKind::PotionBottle,
            vec![
                d(),
                AssetParams { fill: Some(0.2), segments: Some(13), ..d() },
                AssetParams { fill: Some(1.0), ..d() },
            ],
        ),
        (
            AssetKind::Sword,
            vec![d(), AssetParams { segments: Some(7), size: Some([0.3, 1.4, 0.08]), center: [2.0, 0.5, -3.0], ..d() }],
        ),
        (AssetKind::Lantern, vec![d(), AssetParams { size: Some([0.6, 0.36, 0.2]), ..d() }]),
        (AssetKind::Axe, vec![d(), AssetParams { double: Some(true), ..d() }]),
        (
            AssetKind::Rock,
            (0..12).map(|i| AssetParams { seed: Some(i), pieces: Some(1 + i % 6), ..d() }).collect(),
        ),
    ];
    for (kind, list) in cases {
        for p in list {
            for far in [false, true] {
                for textured in [true, false] {
                    if far && !kind.fields().contains(&"far") {
                        continue;
                    }
                    let p = AssetParams { far, textured, ..p.clone() };
                    asset_hash(&mut h, &asset(kind, &p).unwrap());
                }
            }
        }
    }
    h
}

/// The assets' texture files, byte for byte.
#[cfg(feature = "texgen")]
fn asset_textures_hash() -> u64 {
    prop_maps_hash(&[
        "wood_grain", "bark", "roof_tiles", "leather", "glass", "plaster", "iron", "rock",
        "masonry", "foliage",
    ])
}

#[cfg(feature = "texgen")]
fn prop_maps_hash(names: &[&str]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for name in names {
        let maps =
            meshforge::texture::prop_maps(name, &["base_color", "normal", "orm"]).unwrap();
        for (map, w, hh, png) in maps {
            fnv(&mut h, map.as_bytes());
            fnv(&mut h, &w.to_le_bytes());
            fnv(&mut h, &hh.to_le_bytes());
            fnv(&mut h, &png);
        }
    }
    h
}

/// Voxel remesh (overlapping balls and a holed cube, even, projected and
/// adaptive; live and as an op), a live decimate, and skins (live under
/// subdivide, and skin_mesh with its skeleton, weights included). FNV-1a 64
/// over the evaluated positions as f32 bits and the indices.
#[cfg(all(feature = "command", feature = "decimate"))]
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
#[cfg(feature = "modifiers")]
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
#[cfg(feature = "command")]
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
#[cfg(feature = "command")]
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
#[cfg(feature = "command")]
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
#[cfg(feature = "modifiers")]
fn libm_free_cos(a: f32) -> f32 {
    1.0 - a * a / 2.0 + a * a * a * a / 24.0
}
#[cfg(feature = "modifiers")]
fn libm_free_sin(a: f32) -> f32 {
    a - a * a * a / 6.0
}

/// A 25x25 grid dropped onto a box and another hung from two corners
/// (`cloth_simulate`, trig-free inputs):
/// FNV-1a 64 over the cloth's positions as f32 bits. The solver uses libm
/// and IEEE operations only, so native, wasm32, rayon and no-rayon agree.
#[cfg(feature = "command")]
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
#[cfg(feature = "command")]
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
#[cfg(feature = "command")]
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

#[cfg(feature = "command")]
fn cloth_self_hash() -> u64 {
    cloth_self_hash_with(true)
}

/// A 1500-segment cone dropped as cloth: thousands of bending hinges share
/// the apex and the cap's fan vertex, past the colouring's 128 colours, so
/// the overflow range (solved one by one) is exercised. Built with std
/// trig, so native only; with and without rayon it must agree.
#[cfg(feature = "command")]
fn cloth_fan_hash() -> u64 {
    let batch = r#"[{"op":"create_primitive","kind":"cone","name":"fan","radius":0.5,"height":0.3,"segments":1500},{"op":"cloth_simulate","object":"fan","frames":3,"until_rest":false}]"#;
    let mut s = meshforge::command::Session::new();
    let out = s.apply_json(batch);
    assert!(out.starts_with(r#"{"ok":true"#), "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for x in s.preview_buffers("fan", false).unwrap().positions {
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
#[cfg(feature = "command")]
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

/// The default T-shirt (6000 vertices) on the armless dress form, through
/// the `garment` command: FNV-1a 64 over its positions as f32 bits. Unlike
/// the default form with arms (GARMENT_HASH), this shirt's creases cross
/// after the relaxation (76 pairs; at 1500 vertices none do), so the
/// untangle step moves it: its scans and
/// moves must agree across native, wasm32, rayon and no-rayon.
#[cfg(feature = "command")]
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

#[cfg(feature = "command")]
/// A T-shirt sewn from its pattern and settled on the dress form at rest
/// at its flat pattern (`cloth_simulate` with `rest_from_pattern` and a
/// seam angle): pattern rest lengths, flat isometric hinges and dihedral
/// seams. The garment's placement goes through libm, so native, wasm32,
/// rayon and no-rayon agree.
fn cloth_rest_hash() -> u64 {
    cloth_rest_hash_with("")
}

#[cfg(feature = "command")]
/// The same with the bending model picked by the start
/// (`bend_model_from: "start"`): hinges bent at the start stay dihedral.
#[cfg(feature = "command")]
fn cloth_rest_start_hash() -> u64 {
    cloth_rest_hash_with(r#","bend_model_from":"start""#)
}

#[cfg(feature = "command")]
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

#[cfg(feature = "command")]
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
#[cfg(feature = "command")]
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

#[cfg(feature = "command")]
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

/// Rig constraints of every type on a robot arm and a second chain, on top
/// of a keyed action, then baked and sampled: FNV-1a 64 over the shown
/// positions live and baked. f64 sums, sqrt and libm trigonometry: native
/// and wasm32 agree.
#[cfg(feature = "command")]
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
#[cfg(feature = "command")]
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
#[cfg(feature = "command")]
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

/// Knife cuts right through along closed lines and other meshes'
/// outlines, on a turned cube and a grid with merged faces: FNV-1a 64 over
/// the flat preview buffers (positions, UVs, indices).
#[cfg(feature = "command")]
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

/// `hair_fur` on a cube and on an ico sphere, neither unwrapped, the second
/// with gravity and with fins from 20 degrees: FNV-1a 64 over positions, UVs
/// and normals of shells and fins.
#[cfg(feature = "command")]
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

// The pushes are cfg-gated per feature, so `vec![...]` does not fit.
#[allow(clippy::vec_init_then_push)]
fn cases() -> Vec<Case> {
    let mut v = Vec::new();

    // A posed mesh (the `pose` command): skinning through the session.
    #[cfg(feature = "command")]
    v.push(Case {
        name: "pose/leg".to_string(),
        run: Box::new(pose_leg_hash),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "anim/sample".to_string(),
        run: Box::new(anim_sample_hash),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "rig/weights".to_string(),
        run: Box::new(rig_weights_hash),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "rig/constraints".to_string(),
        run: Box::new(rig_constraints_hash),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "rig/weights_mirror".to_string(),
        run: Box::new(rig_weights_mirror_hash),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "rig/weights_swap".to_string(),
        run: Box::new(rig_weights_swap_hash),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "hair/fur".to_string(),
        run: Box::new(hair_fur_hash),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "shading/normals".to_string(),
        run: Box::new(shading_normals_hash),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "shading/hard".to_string(),
        run: Box::new(shading_hard_hash),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "cloth/drape".to_string(),
        run: Box::new(cloth_drape_hash),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "cloth/self".to_string(),
        run: Box::new(cloth_self_hash),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "cloth/fan".to_string(),
        run: Box::new(cloth_fan_hash),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "cloth/moving".to_string(),
        run: Box::new(cloth_moving_hash),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "cloth/rest".to_string(),
        run: Box::new(cloth_rest_hash),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "cloth/rest_start".to_string(),
        run: Box::new(cloth_rest_start_hash),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "cloth/crease".to_string(),
        run: Box::new(cloth_crease_hash),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "garment/armless".to_string(),
        run: Box::new(garment_armless_hash),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "edit/ops".to_string(),
        run: Box::new(edit_ops_hash),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "edit/wave2".to_string(),
        run: Box::new(edit_wave2_hash),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "edit/wave6".to_string(),
        run: Box::new(edit_wave6_hash),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "edit/knife".to_string(),
        run: Box::new(edit_knife_hash),
    });
    #[cfg(all(feature = "command", feature = "boolean"))]
    v.push(Case {
        name: "modifiers/boolean".to_string(),
        run: Box::new(modifiers_boolean_hash),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "modifiers/weld".to_string(),
        run: Box::new(modifiers_weld_hash),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "modifiers/deform".to_string(),
        run: Box::new(modifiers_deform_hash),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "modifiers/wrap".to_string(),
        run: Box::new(modifiers_wrap_hash),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "modifiers/wrap_project".to_string(),
        run: Box::new(modifiers_wrap_project_hash),
    });
    #[cfg(all(feature = "command", feature = "decimate"))]
    v.push(Case {
        name: "modifiers/remesh".to_string(),
        run: Box::new(modifiers_remesh_hash),
    });
    #[cfg(feature = "modifiers")]
    v.push(Case {
        name: "modifiers/deform_zero".to_string(),
        run: Box::new(modifiers_deform_zero_hash),
    });
    // Without `png` the texture file is stored uncompressed: other bytes.
    #[cfg(all(feature = "decimate", feature = "uv", feature = "weights", feature = "png"))]
    v.push(Case {
        name: "ops/animal".to_string(),
        run: Box::new(|| animal_hash(&animals_mixed(1))),
    });
    #[cfg(all(feature = "decimate", feature = "uv", feature = "weights", feature = "png"))]
    v.push(Case {
        name: "ops/animal_070".to_string(),
        run: Box::new(|| animal_hash(&animals_070())),
    });
    #[cfg(all(feature = "decimate", feature = "uv", feature = "weights", feature = "png"))]
    v.push(Case {
        name: "ops/animal_2".to_string(),
        run: Box::new(|| animal_hash(&animals_mixed(2))),
    });
    #[cfg(all(feature = "decimate", feature = "uv", feature = "weights", feature = "png"))]
    v.push(Case {
        name: "ops/animal_plain_2".to_string(),
        run: Box::new(|| animal_hash(&animals_plain(2))),
    });
    v.push(Case {
        name: "scene/scatter".to_string(),
        run: Box::new(scene_scatter_hash),
    });
    v.push(Case {
        name: "asset/kinds".to_string(),
        run: Box::new(asset_kinds_hash),
    });
    v.push(Case {
        name: "asset/vehicle".to_string(),
        run: Box::new(vehicle_hash),
    });
    v.push(Case {
        name: "asset/narrow_tree".to_string(),
        run: Box::new(asset_narrow_tree_hash),
    });
    v.push(Case {
        name: "asset/far".to_string(),
        run: Box::new(asset_far_hash),
    });
    v.push(Case {
        name: "asset/fields_070".to_string(),
        run: Box::new(asset_fields_070_hash),
    });
    v.push(Case {
        name: "asset/remade_080".to_string(),
        run: Box::new(asset_remade_hash),
    });
    #[cfg(feature = "texgen")]
    v.push(Case {
        name: "asset/textures".to_string(),
        run: Box::new(asset_textures_hash),
    });
    #[cfg(feature = "texgen")]
    v.push(Case {
        name: "asset/strata".to_string(),
        run: Box::new(|| prop_maps_hash(&["strata"])),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "curves/ops".to_string(),
        run: Box::new(curves_hash),
    });
    #[cfg(feature = "command")]
    v.push(Case {
        name: "curves/more".to_string(),
        run: Box::new(curves_more_hash),
    });

    // Synthetic: a two-bone bent arm, a three-bone twist limb, a sphere on
    // a short chain (heat with a lot of ties), a jittered grid.
    let (p, t) = cylinder(0.0, 2.0, 0.2, 24, 40);
    let s = chain_skeleton(&["LeftArm", "LeftForeArm", "LeftHand"], &[0.0, 1.0, 2.0]);
    v.push(auto_case("synth/cylinder", p, t, s, AutoWeightsOptions::default()));
    let (p, t) = cylinder(0.0, 2.0, 0.2, 32, 60);
    let s = chain_skeleton(
        &["LeftForeArm", "LeftForeArmTwist", "LeftHand"],
        &[0.0, 1.0, 2.0],
    );
    v.push(auto_case(
        "synth/twist8",
        p,
        t,
        s,
        AutoWeightsOptions {
            max_influences: 8,
            ..Default::default()
        },
    ));
    // A blobby voxel body (lots of equal-distance ties) on a short chain.
    let filled = |x: i32, y: i32, z: i32| -> bool {
        let (x, y, z) = (x as f32, y as f32, z as f32);
        x * x / 64.0 + y * y / 9.0 + z * z / 9.0 < 1.0 || (x - 6.0).powi(2) + y * y + z * z < 16.0
    };
    let (p, t) = voxel_surface(&filled, [-10, -6, -6], [12, 6, 6], 0.1, 3);
    let s = chain_skeleton(&["Spine", "Spine1", "Neck"], &[-0.6, 0.0, 0.6]);
    v.push(auto_case("synth/voxel", p, t, s, AutoWeightsOptions::default()));
    if !cc0_present() {
        eprintln!("determinism: testdata/cc0 absent, CC0 cases skipped");
        return v;
    }
    for tier in ["phone", "game", "full"] {
        let b = cc0_body(tier);
        v.push(auto_case(
            &format!("cc0/{tier}"),
            b.positions.clone(),
            b.tris.clone(),
            b.skel.clone(),
            AutoWeightsOptions::default(),
        ));
        v.push(auto_case(
            &format!("cc0/{tier}/hlab"),
            b.positions.clone(),
            b.tris.clone(),
            b.skel.clone(),
            AutoWeightsOptions::hlab(),
        ));
        v.push(auto_case(
            &format!("cc0/{tier}/correctives"),
            b.positions.clone(),
            b.tris.clone(),
            b.skel.clone(),
            AutoWeightsOptions::for_correctives_runtime(),
        ));
        if tier == "game" {
            v.push(auto_case(
                "cc0/game/hlab-shoulder",
                b.positions.clone(),
                b.tris.clone(),
                b.skel.clone(),
                AutoWeightsOptions {
                    shoulder_style: ShoulderStyle::Hlab,
                    ..AutoWeightsOptions::hlab()
                },
            ));
        }
    }
    // Transfer: the game body's weights onto the CC0 base layer (shorts, top).
    let b = cc0_body("game");
    let idx = flat(&b.tris);
    let body_w = auto_weights_with(
        &TriMeshRef::new(&b.positions, &idx),
        &b.skel,
        &AutoWeightsOptions::default(),
    )
    .unwrap()
    .weights;
    // The same transfers from the hlab-weighted body: byte-identical to the
    // pre-0.4 transfer hashes.
    let body_hlab = auto_weights_with(
        &TriMeshRef::new(&b.positions, &idx),
        &b.skel,
        &AutoWeightsOptions::hlab(),
    )
    .unwrap()
    .weights;
    for g in ["shorts", "top"] {
        for garments in [false, true] {
            let (gp, gt) =
                load_obj(&std::fs::read_to_string(cc0_dir().join(format!("{g}.obj"))).unwrap());
            let (bp, bi, bw, sk) = (b.positions.clone(), idx.clone(), body_hlab.clone(), b.skel.clone());
            let name = if garments {
                format!("cc0/transfer/{g}/garments/hlab")
            } else {
                format!("cc0/transfer/{g}/hlab")
            };
            v.push(Case {
                name,
                run: Box::new(move || {
                    let gi = flat(&gt);
                    let src = SkinnedMeshRef {
                        mesh: TriMeshRef::new(&bp, &bi),
                        weights: &bw,
                    };
                    let opts = if garments {
                        TransferOptions::for_garments(&sk)
                    } else {
                        TransferOptions::default()
                    };
                    hash_out(&transfer_weights_with(&src, &TriMeshRef::new(&gp, &gi), &opts).unwrap())
                }),
            });
        }
    }
    for g in ["shorts", "top"] {
        let (gp, gt) = load_obj(&std::fs::read_to_string(cc0_dir().join(format!("{g}.obj"))).unwrap());
        let (bp, bi, bw) = (b.positions.clone(), idx.clone(), body_w.clone());
        v.push(Case {
            name: format!("cc0/transfer/{g}"),
            run: Box::new(move || {
                let gi = flat(&gt);
                let src = SkinnedMeshRef {
                    mesh: TriMeshRef::new(&bp, &bi),
                    weights: &bw,
                };
                let out =
                    transfer_weights_with(&src, &TriMeshRef::new(&gp, &gi), &TransferOptions::default())
                        .unwrap();
                hash_out(&out)
            }),
        });
        // The garment preset (cuff cap + loose blend, design §15).
        let (gp, gt) = load_obj(&std::fs::read_to_string(cc0_dir().join(format!("{g}.obj"))).unwrap());
        let (bp, bi, bw, sk) = (b.positions.clone(), idx.clone(), body_w.clone(), b.skel.clone());
        v.push(Case {
            name: format!("cc0/transfer/{g}/garments"),
            run: Box::new(move || {
                let gi = flat(&gt);
                let src = SkinnedMeshRef {
                    mesh: TriMeshRef::new(&bp, &bi),
                    weights: &bw,
                };
                let opts = TransferOptions::for_garments(&sk);
                let out = transfer_weights_with(&src, &TriMeshRef::new(&gp, &gi), &opts).unwrap();
                hash_out(&out)
            }),
        });
    }
    v
}

/// Recorded hashes: (case, native, wasm32). `0` = not recorded for that
/// target yet (the test then only checks run-to-run and thread equality).
///
/// 0.4 (design §21): the default profile gained the reach cap and lost the
/// hip crease, clavicle sternum and face passes, so every case on the
/// default path moved (the synthetic ones, `cc0/{phone,game,full}`, and the
/// four transfers, whose source is the default-weighted game body). The
/// old default is the `hlab` profile: `cc0/*/hlab`, `cc0/*/correctives`
/// (built on it) and `cc0/game/hlab-shoulder` keep their hashes.
const EXPECTED: &[(&str, u64, u64)] = &[
    // Synthetic inputs are built with std sin/cos, which may differ by an
    // ulp between targets, so they carry no wasm hash.
    ("synth/cylinder", 0xfe678f8035402f13, 0),
    ("synth/twist8", 0xf9fb7da5c9cf07e1, 0),
    ("synth/voxel", 0xada184b3de0999c7, 0),
    // CC0 cases: wasm32 (with and without simd128) measured equal to
    // native (bench-weights --det-hash under node; face pass, design §19:
    // farm job e901def4, x86_64, simd128 on and off).
    ("cc0/phone", 0x2f0e999a3715fd7d, 0x2f0e999a3715fd7d),
    ("cc0/phone/hlab", 0x2c377fa2aa72e5e5, 0x2c377fa2aa72e5e5),
    ("cc0/phone/correctives", 0x2c377fa2aa72e5e5, 0x2c377fa2aa72e5e5),
    ("cc0/game", 0x74d6ccac9e651d3a, 0x74d6ccac9e651d3a),
    ("cc0/game/hlab", 0x00b00d83f86b6387, 0x00b00d83f86b6387),
    ("cc0/game/correctives", 0xe7222c821e935732, 0xe7222c821e935732),
    ("cc0/game/hlab-shoulder", 0xbe03342c17c577fc, 0xbe03342c17c577fc),
    ("cc0/full", 0x0739634490f09b7b, 0x0739634490f09b7b),
    ("cc0/full/hlab", 0x948115f5e3b96cb4, 0x948115f5e3b96cb4),
    ("cc0/full/correctives", 0x094a639731034083, 0x094a639731034083),
    ("cc0/transfer/shorts", 0x017f9be445552cec, 0x017f9be445552cec),
    ("cc0/transfer/top", 0x32f46e8c3f6dc00b, 0x32f46e8c3f6dc00b),
    ("cc0/transfer/shorts/garments", 0xcbb0ab7535410a93, 0),
    ("cc0/transfer/top/garments", 0xccd6900e71fb433d, 0),
    ("cc0/transfer/shorts/hlab", 0x1dc5e7a21fbd0592, 0x1dc5e7a21fbd0592),
    ("cc0/transfer/shorts/garments/hlab", 0xf906e9e573ed83f2, 0),
    ("cc0/transfer/top/hlab", 0xc3b7f03aa723afa2, 0xc3b7f03aa723afa2),
    ("cc0/transfer/top/garments/hlab", 0x96da426f1f23ce39, 0),
    // The posed leg: measured equal on native and wasm32 (bench-weights
    // --det-hash under node, and web/test/wasm-session.test.mjs).
    ("pose/leg", 0x15e3a6c22cdb4eb6, 0x15e3a6c22cdb4eb6),
    // Shape keys and a sampled action on the leg and a grid: the same on
    // native (rayon and no-rayon) and wasm32 (bench-weights --det-hash
    // under node), boat check run c1 at aa06806.
    ("anim/sample", 0xcbcddf5296e2a8a0, 0xcbcddf5296e2a8a0),
    // Weight editing on the auto-weighted leg, then posed (rig-weights;
    // native with and without rayon and wasm32 agree).
    ("rig/weights", 0xaf76120fcaffdc45, 0xaf76120fcaffdc45),
    // Every rig constraint, live and baked, on a keyed two-chain rig
    // (constraints): native with and without rayon and wasm32 agree.
    ("rig/constraints", 0xd6829a8ee3b1ee9b, 0xd6829a8ee3b1ee9b),
    // Weight levels, quantize and mirror (constraints): the same.
    ("rig/weights_mirror", 0xa91919d1adbc4b22, 0xa91919d1adbc4b22),
    // Swapped sides, an inverted group and a weight layer: the same.
    ("rig/weights_swap", 0xbf93cbcd84e94a2c, 0xbf93cbcd84e94a2c),
    // Fur shells and fins (see `hair_fur_hash`): native with rayon, without,
    // and wasm32 measured equal.
    ("hair/fur", 0xafcd46350c2e4875, 0xafcd46350c2e4875),
    // The cloth drape and a sheet hung from two pins: the same on native
    // and wasm32 (bench-weights --det-hash under node), with and without
    // rayon.
    ("cloth/drape", 0x94705e9ee144aad3, 0x94705e9ee144aad3),
    // Native only (std trig input); rayon and no-rayon must agree.
    ("cloth/fan", 0x108633af723cbca9, 0),
    // A strip piling onto itself (self-collision contacts): the same on
    // native and wasm32 (bench-weights --det-hash under node, farm job
    // eb963204 at selfcol-skip cd0a1d8), with and without rayon.
    ("cloth/self", 0xc4686902d58b458b, 0xc4686902d58b458b),
    // A cape pinned to a turning, moving box: same on native and wasm32
    // (bench-weights --det-hash under node), with and without rayon.
    ("cloth/moving", 0x4dc65d3ecb5bb98a, 0x4dc65d3ecb5bb98a),
    // A T-shirt at rest at its flat pattern (rest_from_pattern, a seam
    // angle) on the dress form: same on native and wasm32 (bench-weights
    // --det-hash under node), with and without rayon.
    ("cloth/rest", 0x4e7ffa66278fc8cb, 0x4e7ffa66278fc8cb),
    // The same with bend_model_from "start" (hinges bent at the start
    // stay dihedral): same on native and wasm32, with and without rayon.
    ("cloth/rest_start", 0xa53483d7d6036562, 0xa53483d7d6036562),
    // A strip piling onto itself with the rest-state self-collision
    // exclusion, then untangled, and a crossed folded strip untangled: the
    // same on native and wasm32 (bench-weights --det-hash under node, boat
    // bx_hw2hx4ru at cc18094), with and without rayon.
    ("cloth/crease", 0x5ea8435aad159abc, 0x5ea8435aad159abc),
    // The default shirt on the armless dress form (the untangle step moves
    // it: it crosses before, none after; tshirt.rs
    // the_armless_pin_goes_through_untangle): native and wasm32 (bench-weights --det-hash under node), with
    // and without rayon.
    ("garment/armless", 0x3d39cfa1441b2837, 0x3d39cfa1441b2837),
    // Shading commands on a subdivided cube (auto smooth, flip, recalculate,
    // weighted normals, transfer): native and wasm32 (bench-weights
    // --det-hash under node), with and without rayon (boat, branch normals).
    ("shading/normals", 0xfd140ff72d9a1311, 0xfd140ff72d9a1311),
    // Sharp edges and flat faces together: the shown normals
    // (effective_normals), native (rayon and not) and wasm32 measured equal
    // (bench-weights --det-hash under node, boat bx_kebyy9bz).
    ("shading/hard", 0xdfa02a7b81136fd5, 0xdfa02a7b81136fd5),
    // The wave-2 edit commands (smooth, symmetrize, convex_hull, spin,
    // screw, triangulate, tris_to_quads, separate) on libm/IEEE-only
    // inputs: native and wasm32 (bench-weights --det-hash under node, boat
    // bx_ntz29yud at 9f66fd4), with and without rayon.
    ("edit/wave2", 0xcff83ca6cc540fdd, 0xcff83ca6cc540fdd),
    // The wave-6 edit commands (proportional transform, slides, bridge
    // chains with a curve and profile, border dissolve,
    // delimits). Native value with rayon from boat bx_4h65m2nd at 038f8c3c;
    // this test and bench-weights --det-hash ask wasm32 for the same.
    ("edit/wave6", 0x04bbd3ac85edd7e3, 0x04bbd3ac85edd7e3),
    // Knife cuts right through (closed lines and outlines). NOT MEASURED YET:
    // native with rayon and wasm32 (bench-weights --det-hash under node).
    ("edit/knife", 0, 0),
    // The edit batch (bridge, bisect, limited dissolve, grid fill, fill fan,
    // dissolve; corners on an open border keep their values): native with
    // rayon and wasm32 (bench-weights --det-hash under node, boat
    // bx_vuqnewbz at cc00a537) measured equal.
    ("edit/ops", 0x782114c95016d62c, 0x782114c95016d62c),
    // Live boolean modifiers (bevel, boolean with an arrayed operand,
    // subdivide; union, mirror, subdivide), operands moved after adding:
    // native (rayon and no-rayon) and wasm32 measured equal (bench-weights
    // --det-hash under node, boat bx_6jtv8yvu at 6aaecce).
    ("modifiers/boolean", 0x59bc394f3e4e0e24, 0x59bc394f3e4e0e24),
    // Weld, smooth and cast modifiers (mod-weld): native (rayon and
    // no-rayon) and wasm32 (bench-weights --det-hash under node).
    ("modifiers/weld", 0xbfbb86468efcf90f, 0xbfbb86468efcf90f),
    // The deform modifiers (two lattices and a wave along normals on an
    // ico sphere; twist, bend, taper, stretch and a one-axis wave on a
    // bar): native (rayon and no-rayon) and wasm32 measured equal
    // (bench-weights --det-hash under node, boat runs d1 at ea9dd93 and
    // gB at 64da72b).
    ("modifiers/deform", 0x2bc1ad3c24d6dd13, 0x2bc1ad3c24d6dd13),
    // Live shrinkwrap (nearest, project) and wireframe modifiers, the
    // target moved after adding (mod-wrap track): native (rayon and
    // no-rayon) and wasm32 measured equal (bench-weights --det-hash under
    // node: boat runs gB2 bx_t43rernq at 5cf7a6c and gC bx_xrcyttmj at
    // 768a271).
    ("modifiers/wrap", 0x69d88ba485a2244e, 0x69d88ba485a2244e),
    // Projections along vertex normals onto a 5,120-triangle target
    // (on_surface, inside, outside, culled outside_surface) and simple
    // deforms of a bar whose limit coordinate starts at -0.0 (perf-wrap
    // review). deform_zero: main 40b19c3f (with only this file) and
    // perf-wrap c0c225d measured equal, native with rayon and without (boat
    // run r4), wasm32 on main and 4ac5baa (r7). wrap_project (radius-1
    // target at 5 subdivisions, 115452e): perf-wrap measured equal native
    // with rayon, without, and wasm32, and main with rayon (r8).
    ("modifiers/wrap_project", 0x38747d02e967b0ce, 0x38747d02e967b0ce),
    ("modifiers/deform_zero", 0x2443e7413547fe58, 0x2443e7413547fe58),
    // One animal per species on offer (dog, cat, fox): skin, far version,
    // texture, weights and clips. Version 1 is what meshforge 0.7.0 drew:
    // its session files need it, so these two values never change. The
    // second: the defaults and three animals far from them.
    ("ops/animal", 0x534f4377d026bc26, 0x534f4377d026bc26),
    ("ops/animal_070", 0x8fe10f2253d649f6, 0x8fe10f2253d649f6),
    ("ops/animal_2", 0x9b3805e5425a6401, 0x9b3805e5425a6401),
    ("ops/animal_plain_2", 0xdb63c2a73f91c854, 0xdb63c2a73f91c854),
    // Poisson-disk scatter with align, tilt, spin and scale ranges, and its
    // copies as one mesh (scene-io track).
    ("scene/scatter", 0x9b631a921655b74a, 0x9b631a921655b74a),
    // Every `asset` kind (positions, colours, UVs, normals, face materials,
    // tags; textured, solid-leaved and flat; seed 5 for the seeded kinds), the
    // [2, 4, 2] tree and the prop maps: native with rayon, without, and wasm32 measured equal
    // (lindii-props, boat run f1); the versions for a distance (run far5).
    ("asset/kinds", 0xc24bbcc6c185abdb, 0xc24bbcc6c185abdb),
    ("asset/narrow_tree", 0xca4b3f480e851732, 0xca4b3f480e851732),
    ("asset/far", 0x42019bbf3a4fd1c9, 0x42019bbf3a4fd1c9),
    // The kinds remade for 0.8.0 (see `asset_remade_hash`).
    ("asset/remade_080", 0xbe5789b3f9398171, 0xbe5789b3f9398171),
    // Measured in the released 0.7.0 (see `asset_fields_070_hash`).
    ("asset/fields_070", 0x461068e39fa872b0, 0x461068e39fa872b0),
    // Vehicles (see `vehicle_hash`): native with rayon, without, and wasm32
    // measured equal (lindii-vehicle, boat run m3).
    ("asset/vehicle", 0x0d2639dfa546623a, 0x0d2639dfa546623a),
    ("asset/textures", 0xb3193089e41de3fa, 0xb3193089e41de3fa),
    // The rock's picture since 0.8.0.
    ("asset/strata", 0x7abaf0414722f33f, 0x7abaf0414722f33f),
    // Curve objects: curve_to_mesh, a live curve_deform and text on a
    // curve: native (no rayon) and wasm32 measured equal (bench-weights
    // --det-hash, boat bx_gpw8chj8).
    ("curves/ops", 0xf792298a920b304b, 0xf792298a920b304b),
    // Native (rayon and no rayon) and wasm32 measured equal.
    ("curves/more", 0xb703df5978816c54, 0xb703df5978816c54),
    // Voxel remesh, live decimate and skin: native (rayon and no rayon) and
    // wasm32 measured equal.
    ("modifiers/remesh", 0xc9472ef2197cf75b, 0xc9472ef2197cf75b),
];

fn expected(name: &str) -> Option<u64> {
    let e = EXPECTED.iter().find(|e| e.0 == name)?;
    let h = if cfg!(target_family = "wasm") { e.2 } else { e.1 };
    (h != 0).then_some(h)
}

#[test]
fn weights_bit_identical_across_runs_and_threads() {
    let print = std::env::var_os("MESHFORGE_PRINT_HASHES").is_some();
    // MESHFORGE_DET_CASES=a,b: only the cases whose names start with one
    // of these (slow emulated targets); unset runs every case. Every name
    // must match a case, and a filtered run prints a SKIP line, which the
    // merge gate refuses.
    let only: Option<Vec<String>> = std::env::var("MESHFORGE_DET_CASES")
        .ok()
        .map(|v| v.split(',').map(|n| n.trim().to_string()).collect());
    let all = cases();
    let total = all.len();
    for n in only.iter().flatten() {
        assert!(
            !n.is_empty() && all.iter().any(|c| c.name.starts_with(n.as_str())),
            "MESHFORGE_DET_CASES: '{n}' matches no case"
        );
    }
    let mut mismatched = Vec::new();
    let mut ran = 0;
    for c in all {
        if only.as_ref().is_some_and(|o| !o.iter().any(|p| c.name.starts_with(p.as_str()))) {
            continue;
        }
        ran += 1;
        let h0 = (c.run)();
        let h1 = (c.run)();
        assert_eq!(h0, h1, "{}: two runs differ", c.name);
        #[cfg(feature = "rayon")]
        for threads in [1usize, 2, 4, 8] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            let h = pool.install(|| (c.run)());
            assert_eq!(h, h0, "{}: {threads} threads differ from the default pool", c.name);
        }
        if print {
            eprintln!("    (\"{}\", 0x{h0:016x}),", c.name);
        }
        if let Some(e) = expected(&c.name) {
            if e != h0 {
                mismatched.push(format!("{}: got 0x{h0:016x}, recorded 0x{e:016x}", c.name));
            }
        }
    }
    if only.is_some() {
        eprintln!("\nSKIP determinism: ran {ran} of {total} cases (MESHFORGE_DET_CASES)");
    }
    assert!(
        mismatched.is_empty(),
        "weights changed (if deliberate, update EXPECTED):\n{}",
        mismatched.join("\n")
    );
}

/// The hlab profile's CC0 hashes (the default profile's on main until
/// 0.4, design §21): before the grip work (abcdc1c)
/// and since the hip crease pass (design §16) and the clavicle sternum pass
/// (design §18) and its second pass (§18.4: the ramp ceiling, the arm
/// fade and the trunk band's continuous top-4), and the face pass (§19:
/// the jaw off the upper face, the neck off the face), the deliberate
/// changes. The face pass left the two transfer cases' hashes as they
/// were.
/// `AutoWeightsOptions::hlab()` must stay byte-identical to them.
const MAIN_DEFAULT: &[(&str, u64)] = &[
    ("cc0/phone/hlab", 0x2c377fa2aa72e5e5),
    ("cc0/game/hlab", 0x00b00d83f86b6387),
    ("cc0/game/hlab-shoulder", 0xbe03342c17c577fc),
    ("cc0/full/hlab", 0x948115f5e3b96cb4),
    ("cc0/transfer/shorts/hlab", 0x1dc5e7a21fbd0592),
    ("cc0/transfer/top/hlab", 0xc3b7f03aa723afa2),
];

#[test]
fn hlab_profile_equals_the_old_default() {
    if !cc0_present() {
        return;
    }
    for c in cases() {
        if let Some(&(_, m)) = MAIN_DEFAULT.iter().find(|e| e.0 == c.name) {
            assert_eq!((c.run)(), m, "{}: hlab profile differs from the old default", c.name);
        }
    }
}

#[test]
fn phone_identical_under_both_profiles() {
    if !cc0_present() {
        return;
    }
    let b = cc0_body("phone");
    let idx = flat(&b.tris);
    let mesh = TriMeshRef::new(&b.positions, &idx);
    let d = auto_weights_with(&mesh, &b.skel, &AutoWeightsOptions::hlab()).unwrap();
    let c = auto_weights_with(&mesh, &b.skel, &AutoWeightsOptions::for_correctives_runtime()).unwrap();
    assert_eq!(hash_out(&d), hash_out(&c), "phone hands must not change under the correctives profile");
}

/// The self-collision case really has contacts: without them the strip
/// ends elsewhere.
#[cfg(feature = "command")]
#[test]
fn cloth_self_case_has_contacts() {
    assert_ne!(cloth_self_hash_with(true), cloth_self_hash_with(false));
}
