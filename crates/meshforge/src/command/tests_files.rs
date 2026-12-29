//! Command tests for the OBJ, PLY and 3MF files.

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

fn scene() -> Session {
    let mut s = Session::new();
    bx(&mut s, "box", [1.0, 2.0, 3.0], [0.0, 1.0, 0.0]);
    // Without `uv` the box keeps the UVs it was made with.
    #[cfg(feature = "uv")]
    ok(&mut s, json!({"op":"uv_unwrap","object":"box"}));
    ok(&mut s, json!({"op":"set_material","object":"box","name":"red","color":[1,0,0,1],"roughness":0.4}));
    ok(&mut s, json!({"op":"tag","object":"box","name":"lid","faces":[0,1]}));
    ok(&mut s, json!({"op":"duplicate","object":"box","name":"twin","linked":true,"translate":[5,0,0]}));
    s
}

fn text(r: &Value, key: &str) -> String {
    String::from_utf8(base64::decode(r[key].as_str().unwrap()).unwrap()).unwrap()
}

#[test]
fn obj_with_materials_and_groups() {
    let mut s = scene();
    let r = ok(&mut s, json!({"op":"export_obj","path":"out/x.obj"}));
    let (o, m) = (text(&r, "file_base64"), text(&r, "mtl_base64"));
    assert!(o.contains("mtllib x.mtl") && o.contains("usemtl red") && o.contains("g lid"), "{o}");
    assert!(m.contains("newmtl red") && m.contains("Kd 1 0 0"), "{m}");
    assert_eq!(o.lines().filter(|l| l.starts_with("f ")).count(), 12);
    assert_eq!(r["file_bytes"], o.len());
    let mut t = Session::new();
    ok(&mut t, json!({"op":"import_obj","data":r["file_base64"],"name":"back"}));
    let back = &t.object("back").unwrap().mesh;
    assert_eq!((back.num_vertices(), back.num_faces()), (16, 12));
    assert_eq!(r["stats"]["bbox"]["max"][0], 5.5);
    let brief = run(&mut s, json!({"op":"export_obj","reply":"brief"}));
    assert!(!brief.to_string().contains(r["file_base64"].as_str().unwrap()), "elided in brief replies");
}

#[test]
fn ply_both_ways() {
    let mut s = scene();
    for f in ["binary", "ascii"] {
        for z in [false, true] {
            let r = ok(&mut s, json!({"op":"export_ply","objects":["box"],"format":f,"z_up":z}));
            let mut t = Session::new();
            ok(&mut t, json!({"op":"import_ply","data":r["file_base64"],"name":"back","z_up":z}));
            let (a, b) = (&s.object("box").unwrap().world_mesh("test", u64::MAX).unwrap().bounding_box().unwrap(), &t.object("back").unwrap().mesh);
            assert_eq!(*a, b.bounding_box().unwrap(), "{f} {z}");
            assert_eq!(b.num_faces(), 6, "{f}");
            b.validate().unwrap();
            ok(&mut t, json!({"op":"undo"}));
            assert!(t.objects().is_empty());
        }
    }
}

#[test]
fn threemf_package() {
    let mut s = scene();
    let r = ok(&mut s, json!({"op":"export_3mf","mm_per_unit":10}));
    let b = base64::decode(r["file_base64"].as_str().unwrap()).unwrap();
    assert_eq!(&b[..4], b"PK\x03\x04");
    assert!(r["warnings"].is_null(), "{r}");
    ok(&mut s, json!({"op":"make_single_user","objects":"twin"}));
    ok(&mut s, json!({"op":"delete_faces","object":"twin","faces":[0]}));
    let r = ok(&mut s, json!({"op":"export_3mf"}));
    assert!(r["warnings"].to_string().contains("not closed"), "{r}");
}

#[test]
fn bad_files_and_arguments() {
    let mut s = scene();
    err(&mut s, json!({"op":"export_3mf","mm_per_unit":0}));
    err(&mut s, json!({"op":"export_obj","path":" "}));
    err(&mut s, json!({"op":"export_obj","normals":"flat","angle_deg":20}));
    err(&mut s, json!({"op":"export_ply","objects":["nope"]}));
    for t in [
        "",
        "ply\n",
        "ply\nformat ascii 1.0\nelement vertex 4000000000\nproperty float x\nproperty float y\nproperty float z\nend_header\n0 0 0\n",
        "ply\nformat binary_little_endian 1.0\nelement vertex 3\nproperty float x\nend_header\n",
        "ply\nformat ascii 1.0\nelement vertex 1\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n0 0 0\n3 0 1 2\n",
    ] {
        let e = err(&mut s, json!({"op":"import_ply","data":base64::encode(t.as_bytes())}));
        assert_eq!(e["code"], "import", "{t:?}: {e}");
    }
    // The header alone runs into the face budget.
    let mut small = Session::new();
    ok(&mut small, json!({"op":"set_limits","max_faces":10}));
    bx(&mut s, "many", [1.0; 3], [0.0; 3]);
    ok(&mut s, json!({"op":"subdivide","object":"many"}));
    let r = ok(&mut s, json!({"op":"export_ply","objects":["many"]}));
    let e = err(&mut small, json!({"op":"import_ply","data":r["file_base64"]}));
    assert_eq!(e["code"], "budget_exceeded", "{e}");
}
