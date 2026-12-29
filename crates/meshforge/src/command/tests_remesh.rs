//! `remesh`, `skin_mesh` and the remesh, decimate and skin modifiers.

use super::Session;
use serde_json::{json, Value};

fn run(s: &mut Session, c: Value) -> Value {
    serde_json::from_str(&s.apply_json(&c.to_string())).unwrap()
}

fn ok(s: &mut Session, c: Value) -> Value {
    let r = run(s, c);
    assert_eq!(r["ok"], true, "{r}");
    r["result"].clone()
}

fn fails(s: &mut Session, c: Value, field: &str, has: &str) {
    let r = run(s, c);
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["error"]["field"], field, "{r}");
    assert!(r["error"].to_string().contains(has), "{r}");
}

fn faces(s: &Session, n: &str) -> usize {
    s.object(n).unwrap().mesh.num_faces()
}

#[test]
fn voxel_remesh_and_undo() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c","size":1}),
    );
    let r = ok(
        &mut s,
        json!({"op":"remesh","object":"c","voxel_size":0.1,"reply":"full"}),
    );
    assert!(
        r["warnings"].to_string().contains("uv_unwrap") || r["warnings"].is_null(),
        "{r}"
    );
    assert_eq!(faces(&s, "c"), 726);
    assert!(s.object("c").unwrap().mesh.boundary_loops().is_empty());
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(faces(&s, "c"), 6);
    ok(&mut s, json!({"op":"redo"}));
    assert_eq!(faces(&s, "c"), 726);
}

#[test]
fn voxel_remesh_refusals() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c","size":1}),
    );
    let c = |v: f32| json!({"op":"remesh","object":"c","voxel_size":v});
    fails(&mut s, c(0.0), "voxel_size", "> 0");
    fails(&mut s, c(-1.0), "voxel_size", "> 0");
    // 6e6 faces are over the default 200,000.
    fails(&mut s, c(0.001), "voxel_size", "budget_exceeded");
    ok(
        &mut s,
        json!({"op":"set_limits","max_faces":16_000_000,"max_total_faces":60_000_000}),
    );
    fails(&mut s, c(0.0007), "voxel_size", "MiB");
    fails(
        &mut s,
        json!({"op":"remesh","object":"c","voxel_size":0.1,"adaptivity":2}),
        "adaptivity",
        "0..=1",
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"grid","name":"g","nx":2,"ny":2}),
    );
    fails(
        &mut s,
        json!({"op":"remesh","object":"g","voxel_size":0.1}),
        "voxel_size",
        "solidify",
    );
    assert_eq!(faces(&s, "c"), 6);
}

/// Shape keys are vertex layers, so they follow the new surface.
#[test]
fn shape_keys_survive_a_remesh() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c","size":1}),
    );
    ok(
        &mut s,
        json!({"op":"shape_key_add","object":"c","name":"up"}),
    );
    ok(&mut s, json!({"op":"remesh","object":"c","voxel_size":0.2}));
    let o = s.object("c").unwrap();
    assert_eq!(
        crate::shape_keys::offsets(&o.mesh, "up").map(<[_]>::len),
        Some(o.mesh.vertex_slots())
    );
}

#[test]
fn skin_mesh_with_a_skeleton() {
    let mut s = Session::new();
    let c = json!({"op":"skin_mesh","name":"critter","points":[[0,0,0],[0,1,0],[0.6,1.6,0],[-0.6,1.6,0]],
        "edges":[[0,1],[1,2],[1,3]],"radius":0.15,"skeleton":"bones"});
    let r = ok(&mut s, c.clone());
    assert_eq!(r["created_objects"], json!(["critter"]), "{r}");
    let o = s.object("critter").unwrap();
    assert!(o.mesh.skin_weights().is_some());
    assert!(o.mesh.boundary_loops().is_empty());
    ok(
        &mut s,
        json!({"op":"pose","object":"critter","rotations":{"point_1":[0,0,30]}}),
    );
    let r = run(&mut s, c.clone());
    assert_eq!(r["error"]["code"], "object_exists", "{r}");
    let mut d = c.clone();
    d["name"] = json!("other");
    fails(&mut s, d, "skeleton", "bones");
    ok(&mut s, json!({"op":"undo","steps":2}));
    ok(&mut s, c);
    fails(
        &mut s,
        json!({"op":"skin_mesh","points":[[0,0,0],[1,0,0]],"edges":[[0,2]]}),
        "edges",
        "does not exist",
    );
}

#[cfg(feature = "decimate")]
#[test]
fn live_stages() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"b","radius":1,"segments":32,"rings":16}),
    );
    let base = faces(&s, "b");
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"b","modifiers":[
            {"type":"remesh","voxel_size":0.1},
            {"type":"decimate","ratio":0.25}
        ]}),
    );
    let info = s.object("b").unwrap().modifiers_info();
    assert!(
        info.stages.iter().all(|x| x.error.is_none()),
        "{:?}",
        info.stages
    );
    let (a, z) = (info.stages[0].faces, info.stages[1].faces);
    assert!(a > 1000 && z <= a / 2 + 1 && z > a / 3, "{a} {z}");
    // The cage is untouched and still editable.
    assert_eq!(faces(&s, "b"), base);
    ok(
        &mut s,
        json!({"op":"transform","object":"b","target":"object","scale":2}),
    );
    let info = s.object("b").unwrap().modifiers_info();
    assert!(info.stages[0].faces > 3 * a);
    ok(
        &mut s,
        json!({"op":"apply_modifier","object":"b","index":0}),
    );
    assert!(faces(&s, "b") > 3 * a);
}

#[test]
fn live_stage_refusals() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c","size":1}),
    );
    let add = |m: Value| json!({"op":"add_modifier","object":"c","modifier":m});
    for (m, field, has) in [
        (
            json!({"type":"remesh","voxel_size":0}),
            "modifier.voxel_size",
            "> 0",
        ),
        (
            json!({"type":"remesh","voxel_size":0.1,"adaptivity":-1}),
            "modifier.adaptivity",
            "0..=1",
        ),
        (json!({"type":"decimate"}), "modifier.ratio", "exactly one"),
        (
            json!({"type":"decimate","ratio":0.5,"triangles":4}),
            "modifier.ratio",
            "exactly one",
        ),
        (
            json!({"type":"decimate","ratio":1.5}),
            "modifier.ratio",
            "(0, 1]",
        ),
        (
            json!({"type":"skin","points":[]}),
            "modifier.points",
            "points",
        ),
    ] {
        fails(&mut s, add(m), field, has);
    }
    // Too many faces: refused, or an error on the stage once it is live.
    let r = run(&mut s, add(json!({"type":"remesh","voxel_size":0.001})));
    assert_eq!(r["error"]["code"], "budget_exceeded", "{r}");
}

#[test]
fn skin_stage_joins_the_input() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c","size":0.2,"center":[5,0,0]}),
    );
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"c","modifiers":[
            {"type":"skin","points":[[0,0,0],[0,1,0],[1,2,0]],"radius":0.1,"even":false},
            {"type":"subdivide","levels":1}
        ]}),
    );
    let info = s.object("c").unwrap().modifiers_info();
    assert!(
        info.stages.iter().all(|x| x.error.is_none()),
        "{:?}",
        info.stages
    );
    assert_eq!(info.stages[0].faces, 6 + 10);
}

/// Linked copies: a remesh of the source, and one through a copy with
/// `on_edit` all, change the shared mesh; the copy stays in its place.
#[test]
fn linked_copies_follow_a_remesh() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"a","size":1}),
    );
    ok(
        &mut s,
        json!({"op":"duplicate","object":"a","name":"b","linked":true,"translate":[3,0,0]}),
    );
    let at = |s: &Session, n: &str| {
        let m = s.object(n).unwrap().evaluated();
        let b = m.bounding_box().unwrap();
        (m.num_faces(), 0.5 * (b.min[0] + b.max[0]))
    };
    ok(
        &mut s,
        json!({"op":"remesh","object":"a","voxel_size":0.25}),
    );
    assert_eq!(at(&s, "a").0, at(&s, "b").0);
    assert!((at(&s, "b").1 - 3.0).abs() < 1e-5);
    ok(
        &mut s,
        json!({"op":"set_linked_edit","object":"b","on_edit":"all"}),
    );
    ok(&mut s, json!({"op":"remesh","object":"b","voxel_size":0.1}));
    // 6 x 11 x 11 on a sharp cube; the first remesh took a sliver off its
    // corners, so three faces go at each.
    assert_eq!(at(&s, "a").0, 702);
    assert_eq!(at(&s, "b").0, 702);
    assert!(at(&s, "a").1.abs() < 1e-5 && (at(&s, "b").1 - 3.0).abs() < 1e-5);
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(at(&s, "a").0, at(&s, "b").0);
    assert!(at(&s, "a").0 < 200, "{}", at(&s, "a").0);
}

/// Objects without faces are refused by name, and stay as they were.
#[test]
fn curves_hair_and_empties_are_refused() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"ico_sphere","name":"ball","subdivisions":2}),
    );
    ok(
        &mut s,
        json!({"op":"curve_create","name":"path","splines":[{"points":[[0,0,0],[1,0,0]]}]}),
    );
    ok(
        &mut s,
        json!({"op":"hair_generate","object":"ball","name":"fur","count":20,"length":0.1}),
    );
    ok(&mut s, json!({"op":"add_empty","name":"spot"}));
    for (n, has) in [
        ("path", "curve_to_mesh"),
        ("fur", "hair"),
        ("spot", "empty"),
    ] {
        let r = run(&mut s, json!({"op":"remesh","object":n,"voxel_size":0.1}));
        assert_eq!(r["ok"], false, "{r}");
        assert!(r["error"].to_string().contains(has), "{r}");
        for m in [
            json!({"type":"remesh","voxel_size":0.1}),
            json!({"type":"decimate","ratio":0.5}),
            json!({"type":"skin","points":[[0,0,0],[1,0,0]]}),
        ] {
            let r = run(&mut s, json!({"op":"add_modifier","object":n,"modifier":m}));
            assert_eq!(r["ok"], false, "{n}: {r}");
        }
    }
    // The surface under hair can be remeshed: the strands stay.
    ok(
        &mut s,
        json!({"op":"remesh","object":"ball","voxel_size":0.1}),
    );
    assert!(s.object("fur").unwrap().hair.is_some());
}

/// A skin with a skeleton under rig constraints: remeshing keeps the
/// weights, so the constrained pose moves the new surface too.
#[test]
fn a_constrained_skin_can_be_remeshed() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"skin_mesh","name":"arm","points":[[0,0,0],[1,0.1,0],[2,0,0],[2.4,0,0]],
        "radius":0.15,"skeleton":"rig"}),
    );
    ok(
        &mut s,
        json!({"op":"constraint_add","object":"arm","joint":"point_2",
        "constraint":{"type":"ik","target":[1,1.2,0]}}),
    );
    let reach = |s: &mut Session| {
        let r = ok(
            s,
            json!({"op":"query","object":"arm","include":["counts","bbox"]}),
        );
        r.to_string()
    };
    let before = reach(&mut s);
    ok(
        &mut s,
        json!({"op":"remesh","object":"arm","voxel_size":0.06}),
    );
    let o = s.object("arm").unwrap();
    let w = o.mesh.skin_weights().unwrap();
    for v in o.mesh.vertices() {
        let t: f32 = w.get(v.index()).iter().map(|i| i.weight).sum();
        assert!((t - 1.0).abs() < 1e-4, "{t}");
    }
    assert_eq!(o.skeleton.as_deref(), Some("rig"));
    assert_ne!(reach(&mut s), before);
    let r = run(&mut s, json!({"op":"export_glb","reply":"full"}));
    assert_eq!(r["ok"], true, "{r}");
}

/// Seams, sharp edges, UVs and flat shading do not reach a new surface by
/// accident; what is dropped is said.
#[cfg(feature = "uv")]
#[test]
fn edge_marks_and_vertex_groups() {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c","size":1}),
    );
    ok(
        &mut s,
        json!({"op":"mark_sharp","object":"c","select":{"sharper_than_deg":30}}),
    );
    ok(
        &mut s,
        json!({"op":"vertex_group_add","object":"c","group":"soft"}),
    );
    ok(&mut s, json!({"op":"uv_unwrap","object":"c"}));
    let r = ok(&mut s, json!({"op":"remesh","object":"c","voxel_size":0.2}));
    assert!(r["warnings"].to_string().contains("uv_unwrap"), "{r}");
    let m = &s.object("c").unwrap().mesh;
    m.validate().unwrap();
    assert!(m.attr(crate::AttrDomain::Corner, "uv0").is_none());
}

/// A live remesh follows the object's size: scaling it up cannot take the
/// stage past the face limit, nor can triangles made from a remesh's quads.
#[test]
fn live_stages_keep_to_the_face_limit() {
    let mut s = Session::new();
    s.set_max_faces(3000);
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c","size":1}),
    );
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"c","modifiers":[{"type":"remesh","voxel_size":0.1}]}),
    );
    assert_eq!(s.object("c").unwrap().evaluated().num_faces(), 726);
    let r = run(
        &mut s,
        json!({"op":"transform","object":"c","target":"object","scale":[100,100,100]}),
    );
    assert!(
        s.object("c").unwrap().evaluated().num_faces() <= 3000,
        "{r}"
    );
    let mut s = Session::new();
    s.set_max_faces(3000);
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"cube","name":"c","size":1}),
    );
    ok(
        &mut s,
        json!({"op":"set_modifiers","object":"c","modifiers":[{"type":"decimate","ratio":1}]}),
    );
    run(
        &mut s,
        json!({"op":"remesh","object":"c","voxel_size":0.053}),
    );
    assert!(s.object("c").unwrap().evaluated().num_faces() <= 3000);
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        ((self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) % n as u64) as usize
    }
    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
    /// In `lo..hi`; now and then a value no one should send.
    fn num(&mut self, lo: f64, hi: f64) -> Value {
        const ODD: [f64; 12] = [
            0.0, -1.0, 1e-45, 1e-30, 1e-7, 1e9, -1e9, 2e9, 1e30, 1e39, -1e-12, 1e300,
        ];
        if self.one_in(40) {
            return json!(ODD[self.below(ODD.len())]);
        }
        json!((lo + (hi - lo) * self.below(1 << 20) as f64 / f64::from(1 << 20)) as f32)
    }
    fn flag(&mut self) -> Value {
        json!(self.one_in(2))
    }
    /// The skeleton fields of `skin_mesh` and the skin modifier.
    fn skeleton(&mut self, c: &mut Value) {
        let n = 1 + self.below(9);
        let whole = self.one_in(3);
        c["points"] = (0..n)
            .map(|_| {
                // On whole numbers now and then: right angles, equal points.
                let p: Vec<Value> = (0..3)
                    .map(|_| {
                        if whole {
                            json!(self.below(3))
                        } else {
                            self.num(-2.0, 2.0)
                        }
                    })
                    .collect();
                json!(p)
            })
            .collect();
        if !self.one_in(4) {
            c["edges"] = (0..self.below(2 * n))
                .map(|_| json!([self.below(n), self.below(n + 1)]))
                .collect();
            if !self.one_in(3) {
                // A tree: every point once.
                c["edges"] = (1..n).map(|i| json!([self.below(i), i])).collect();
            }
        }
        c["radius"] = self.num(0.01, 0.6);
        if self.one_in(3) {
            c["radii"] = (0..if self.one_in(20) { n + 1 } else { n })
                .map(|_| self.num(0.01, 0.6))
                .collect();
        }
        c["even"] = self.flag();
    }
    fn remesh(&mut self, c: &mut Value) {
        c["voxel_size"] = self.num(0.05, 0.7);
        if self.one_in(3) {
            c["adaptivity"] = self.num(0.0, 1.0);
        }
        if self.one_in(3) {
            c["project"] = self.flag();
        }
    }
    fn command(&mut self, objects: &[String]) -> Value {
        let o = objects[self.below(objects.len())].clone();
        match self.below(9) {
            0..=2 => {
                let mut c = json!({"op":"remesh","object":o});
                self.remesh(&mut c);
                c
            }
            3 | 4 => {
                let mut c = json!({"op":"skin_mesh"});
                self.skeleton(&mut c);
                if self.one_in(3) {
                    c["skeleton"] = json!(format!("bones{}", self.below(1000)));
                }
                c
            }
            5..=7 => {
                let mut m = match self.below(3) {
                    0 => json!({"type":"remesh"}),
                    1 => json!({"type":"decimate"}),
                    _ => json!({"type":"skin"}),
                };
                match m["type"].as_str() {
                    Some("remesh") => self.remesh(&mut m),
                    Some("skin") => self.skeleton(&mut m),
                    _ => {
                        let k = ["ratio", "triangles", "error"][self.below(3)];
                        m[k] = if k == "triangles" {
                            json!(self.below(400))
                        } else {
                            self.num(0.0, 1.0)
                        };
                        m["guard"] = self.flag();
                        m["lock_boundary"] = self.flag();
                    }
                }
                json!({"op":"set_modifiers","object":o,"modifiers":[m]})
            }
            _ => match self.below(4) {
                0 => json!({"op":"undo"}),
                1 => json!({"op":"delete_faces","object":o,"faces":[self.below(6)]}),
                2 => json!({"op":"apply_modifier","object":o,"index":0}),
                _ => {
                    let k = [self.num(-1.5, 1.5), self.num(0.2, 2.0), self.num(0.0, 2.0)];
                    json!({"op":"transform","object":o,"target":"object","scale":k})
                }
            },
        }
    }
}

/// 20,000 random commands, sizes from hostile to ordinary: each succeeds
/// or says why not and leaves only valid, finite meshes (closed ones where
/// that is promised); none takes long.
#[test]
fn random_remeshes_and_skins() {
    let mut r = Rng(0x9E37_79B9_7F4A_7C15);
    let (mut good, mut bad) = (0, std::collections::BTreeMap::<String, usize>::new());
    let start = std::time::Instant::now();
    for round in 0..1000 {
        let mut s = Session::new();
        // Not by command: undo would take the limits back.
        s.set_max_faces(3000);
        s.set_max_total_faces(12_000);
        let shapes = [
            json!({"kind":"cube","size":1}),
            json!({"kind":"ico_sphere","radius":0.8,"subdivisions":2}),
            json!({"kind":"grid","nx":4,"ny":4}),
            json!({"kind":"torus","segments":12,"rings":6}),
            json!({"kind":"cylinder","segments":9,"capped":false}),
        ];
        let mut c = shapes[r.below(shapes.len())].clone();
        c["op"] = json!("create_primitive");
        c["name"] = json!("a");
        ok(&mut s, c);
        for _ in 0..20 {
            let names: Vec<String> = s.objects().iter().map(|o| o.name.clone()).collect();
            let cmd = if names.is_empty() {
                json!({"op":"create_primitive","kind":"cube"})
            } else {
                r.command(&names)
            };
            let t = std::time::Instant::now();
            let out = run(&mut s, cmd.clone());
            assert!(t.elapsed().as_secs() < 20, "{:?}: {cmd}", t.elapsed());
            if out["ok"] == true {
                good += 1;
                for o in s.objects() {
                    for m in [&o.mesh, &*o.evaluated()] {
                        m.validate()
                            .unwrap_or_else(|e| panic!("round {round}: {e:?} after {cmd}"));
                        assert!(
                            m.positions().iter().flatten().all(|x| x.is_finite()),
                            "{cmd}"
                        );
                        assert!(m.num_faces() <= 3000, "{} faces: {cmd}", m.num_faces());
                    }
                }
                let made = match cmd["op"].as_str() {
                    Some("remesh") => s.object(cmd["object"].as_str().unwrap()),
                    Some("skin_mesh") => s.objects().last().map(|o| &**o),
                    _ => None,
                };
                if let Some(o) = made {
                    assert!(
                        o.mesh.boundary_loops().is_empty(),
                        "round {round}: open after {cmd}"
                    );
                }
            } else {
                let e = &out["error"];
                assert_ne!(e["code"], "internal", "{cmd}: {out}");
                assert!(
                    e["message"].as_str().is_some_and(|m| m.len() > 10),
                    "{cmd}: {out}"
                );
                assert!(
                    !e.to_string().contains("(a bug)")
                        && !e.to_string().contains("voxel remesh failed"),
                    "{cmd}: {out}"
                );
                *bad.entry(format!("{} {} {}", cmd["op"], e["code"], e["field"]))
                    .or_default() += 1;
            }
        }
    }
    println!(
        "{good} succeeded in {:?}; refused: {bad:#?}",
        start.elapsed()
    );
    // Without decimate its stages and adaptive remeshes are refused.
    let least = if cfg!(feature = "decimate") {
        8000
    } else {
        5000
    };
    assert!(good > least, "{good}");
}
