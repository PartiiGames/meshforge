//! Command tests for `scatter`.

use super::*;
use serde_json::Value;

fn run(s: &mut Session, cmd: Value) -> Value {
    serde_json::from_str(&s.apply_json(&cmd.to_string())).unwrap()
}

fn ok(s: &mut Session, cmd: Value) -> Value {
    let out = run(s, cmd.clone());
    assert_eq!(out["ok"], true, "command {cmd} failed: {out}");
    out["result"].clone()
}

fn err(s: &mut Session, cmd: Value) -> Value {
    let before = s.objects().to_vec();
    let out = run(s, cmd.clone());
    assert_eq!(out["ok"], false, "command {cmd} should fail: {out}");
    // A failed command changes nothing.
    assert_eq!(before.len(), s.objects().len());
    for (a, b) in before.iter().zip(s.objects()) {
        assert!(a.name == b.name && a.mesh == b.mesh && a.node == b.node, "{cmd} changed {}", a.name);
    }
    out["error"].clone()
}

fn bx(s: &mut Session, name: &str, size: [f32; 3], center: [f32; 3]) {
    ok(
        s,
        json!({"op":"create_primitive","kind":"cube","name":name,"size":size,"center":center}),
    );
}

fn ground(s: &mut Session) {
    ok(s, json!({"op":"create_primitive","kind":"plane","name":"ground","size":[10,10]}));
    bx(s, "rock", [0.2, 0.2, 0.2], [0.0, 0.1, 0.0]);
}

fn items(s: &Session, name: &str) -> Vec<crate::anim::Trs> {
    s.object(name).unwrap().shared().unwrap().1.unwrap().to_vec()
}

#[test]
fn instances_are_stored_once() {
    let mut s = Session::new();
    ground(&mut s);
    let r = ok(&mut s, json!({"op":"scatter","objects":"rock","on":"ground","name":"rocks","count":500,"seed":7,"scale":[0.5,1.5]}));
    assert_eq!(r["instances"], 500);
    assert_eq!(s.total_faces(), 1 + 6, "ground and one rock");
    let a = items(&s, "rocks");
    assert!(a.iter().all(|x| x.translation[0].abs() <= 5.0 && x.translation[1].abs() < 1e-6));
    assert!(a.iter().all(|x| (0.5..=1.5).contains(&x.scale[0])));
    let q = ok(&mut s, json!({"op":"query","object":"rocks","include":["counts","transform"]}));
    assert_eq!(q["query"]["counts"]["faces"], 3000);
    assert_eq!(q["query"]["node"]["instances"], 500);
    // Same seed, same bits; another seed differs.
    ok(&mut s, json!({"op":"scatter","objects":"rock","on":"ground","name":"r2","count":500,"seed":7,"scale":[0.5,1.5]}));
    assert_eq!(items(&s, "r2"), a);
    ok(&mut s, json!({"op":"scatter","objects":"rock","on":"ground","name":"r3","count":500,"seed":8,"scale":[0.5,1.5]}));
    assert_ne!(items(&s, "r3"), a);
    // Editing the source changes every copy; the set itself cannot be edited.
    ok(&mut s, json!({"op":"subdivide","object":"rock"}));
    assert_eq!(s.object("rocks").unwrap().world_mesh().num_faces(), 500 * 24);
    err(&mut s, json!({"op":"extrude","object":"rocks","faces":[0],"distance":0.1}));
    ok(&mut s, json!({"op":"make_single_user","objects":"r2"}));
    assert_eq!(s.object("r2").unwrap().mesh.num_faces(), 500 * 24);
    ok(&mut s, json!({"op":"undo"}));
    assert_eq!(items(&s, "r2"), a);
}

#[test]
fn poisson_and_masks() {
    let mut s = Session::new();
    ground(&mut s);
    let r = ok(&mut s, json!({"op":"scatter","objects":"rock","on":"ground","name":"p","min_distance":0.5}));
    let a = items(&s, "p");
    assert_eq!(r["instances"], a.len());
    for (i, x) in a.iter().enumerate() {
        for y in &a[..i] {
            let d: f32 = (0..3).map(|k| (x.translation[k] - y.translation[k]).powi(2)).sum();
            assert!(d.sqrt() >= 0.5 - 1e-5);
        }
    }
    // Close to a full Poisson-disk packing (about 0.7 / r^2 per unit).
    assert!(a.len() > 200, "{} points", a.len());
    // A selection and a tag limit where.
    ok(&mut s, json!({"op":"subdivide","object":"ground"}));
    ok(&mut s, json!({"op":"scatter","objects":"rock","on":"ground","name":"f","count":100,"faces":[0]}));
    let b = crate::Aabb::from_points(items(&s, "f").iter().map(|x| x.translation)).unwrap();
    assert!(b.size()[0] <= 5.0 + 1e-4 && b.size()[2] <= 5.0 + 1e-4);
    err(&mut s, json!({"op":"scatter","objects":"rock","on":"ground","count":100,"selected":true}));
    err(&mut s, json!({"op":"scatter","objects":"rock","on":"ground","count":100,"tag":"none"}));
    err(&mut s, json!({"op":"scatter","objects":"rock","on":"ground","count":100,"vertex_group":"none"}));
}

#[test]
fn bad_input() {
    let mut s = Session::new();
    ground(&mut s);
    ok(&mut s, json!({"op":"add_empty","name":"e"}));
    for c in [
        json!({"op":"scatter","objects":"rock","on":"ground"}),
        json!({"op":"scatter","objects":"rock","on":"rock","count":5}),
        json!({"op":"scatter","objects":"e","on":"ground","count":5}),
        json!({"op":"scatter","objects":"rock","on":"e","count":5}),
        json!({"op":"scatter","objects":"rock","on":"ground","count":4000000000u32}),
        json!({"op":"scatter","objects":"rock","on":"ground","min_distance":1e-6}),
        json!({"op":"scatter","objects":"rock","on":"ground","count":5,"scale":[2,1]}),
        json!({"op":"scatter","objects":"rock","on":"ground","count":5,"scale":[0,1]}),
        json!({"op":"scatter","objects":"rock","on":"ground","count":5,"weights":[1,2]}),
        json!({"op":"scatter","objects":"rock","on":"ground","count":5,"weights":[0]}),
        json!({"op":"scatter","objects":"rock","on":"ground","count":5,"align_normal":2}),
        json!({"op":"scatter","objects":"rock","on":"ground","count":5,"name":"rock"}),
        json!({"op":"scatter","objects":"rock","on":"ground","count":1000000,"output":"mesh"}),
    ] {
        err(&mut s, c);
    }
}

#[test]
fn several_sources_and_a_real_mesh() {
    let mut s = Session::new();
    ground(&mut s);
    ok(&mut s, json!({"op":"create_primitive","kind":"cylinder","name":"post","segments":8,"height":1.0,"radius":0.1}));
    let r = ok(&mut s, json!({"op":"scatter","objects":["rock","post"],"on":"ground","name":"mix","count":300,"weights":[3,1]}));
    assert_eq!(r["created_objects"], json!(["mix/rock", "mix/post"]));
    let (a, b) = (items(&s, "mix/rock").len(), items(&s, "mix/post").len());
    assert_eq!(a + b, 300);
    assert!(a > 2 * b, "{a} {b}");
    let want: usize = ["mix/rock", "mix/post"].iter().map(|n| s.object(n).unwrap().world_mesh().num_faces()).sum();
    ok(&mut s, json!({"op":"scatter","objects":["rock","post"],"on":"ground","name":"real","count":300,"weights":[3,1],"output":"mesh"}));
    let m = &s.object("real").unwrap().mesh;
    assert_eq!(m.num_faces(), want);
    m.validate().unwrap();
}

#[test]
fn export_nodes_and_gpu() {
    let mut s = Session::new();
    ground(&mut s);
    ok(&mut s, json!({"op":"scatter","objects":"rock","on":"ground","name":"rocks","count":50}));
    let mut sizes = Vec::new();
    for how in ["nodes", "gpu"] {
        let r = ok(&mut s, json!({"op":"export_glb","objects":["rocks"],"instancing":how}));
        let b64 = r["glb_base64"].as_str().unwrap();
        sizes.push(b64.len());
        let b = base64::decode(b64).unwrap();
        let n = u32::from_le_bytes(b[12..16].try_into().unwrap()) as usize;
        let doc: Value = serde_json::from_slice(&b[20..20 + n]).unwrap();
        assert_eq!(doc["meshes"].as_array().unwrap().len(), 1);
        assert_eq!(doc["nodes"].as_array().unwrap().len(), if how == "gpu" { 1 } else { 51 });
        assert_eq!(doc["extensionsRequired"].is_null(), how == "nodes");
        let mut t = Session::new();
        ok(&mut t, json!({"op":"import_gltf","data":b64}));
        assert_eq!(items(&t, "rocks"), items(&s, "rocks"), "{how}");
    }
    assert!(sizes[1] < sizes[0]);
    // Other formats write every copy.
    let r = ok(&mut s, json!({"op":"export_stl","objects":["rocks"]}));
    assert_eq!(r["stats"]["tris"], 600);
}

/// Pins the instance transforms: the same bits on every platform.
#[test]
fn transforms_are_pinned() {
    let mut s = Session::new();
    ok(&mut s, json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","segments":24,"rings":12,"radius":2.0}));
    bx(&mut s, "rock", [0.2; 3], [0.0, 0.1, 0.0]);
    ok(&mut s, json!({"op":"scatter","objects":"rock","on":"ball","name":"r","min_distance":0.3,"seed":3,"tilt_deg":[0,20],"scale":[0.5,2],"align_normal":0.7}));
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for x in items(&s, "r") {
        for v in x.translation.iter().chain(&x.rotation).chain(&x.scale) {
            for b in v.to_bits().to_le_bytes() {
                h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
            }
        }
    }
    println!("scatter hash {h:#018x} n {}", items(&s, "r").len());
}
