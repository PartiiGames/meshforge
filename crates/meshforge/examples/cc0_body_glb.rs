//! Writes the CC0 MakeHuman test body WITH its base layer (shorts and top)
//! as one glb, bound to the CC0 skeleton, for the memory/time budgets
//! (`scripts/budgets.sh`): `meshforge weights` and the wasm
//! `auto_weights_glb` read it.
//!
//! Every vertex starts fully on `mixamorig:Hips`, only so that the glb
//! carries a glTF skin (the skeleton source); auto weights replace that.
//! The owner's rule for this body: never export it without the base layer,
//! so shorts and top are always in the file. The output is a scratch file
//! for measurements; don't commit it or render it.
//!
//!     cargo run --release -p meshforge --example cc0_body_glb -- <tier> <out.glb>
//!
//! `tier`: `full` (26756 body triangles), `game` (15000) or `phone` (8000).

use meshforge::io::{gltf, obj};
use meshforge::math::MAT4_IDENTITY;
use meshforge::{Scene, Skeleton, SkinWeights};
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 {
        eprintln!("usage: cc0_body_glb <full|game|phone> <out.glb>");
        std::process::exit(2);
    }
    let tier = &args[1];
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/cc0/makehuman");
    let read = |f: &str| std::fs::read(dir.join(f)).unwrap_or_else(|e| panic!("{f}: {e}"));

    let mut skel = Skeleton::new();
    for l in String::from_utf8(read("skeleton.txt")).unwrap().lines() {
        if l.starts_with('#') || l.trim().is_empty() {
            continue;
        }
        let f: Vec<&str> = l.split_whitespace().collect();
        let parent: i32 = f[1].parse().unwrap();
        let mut m = MAT4_IDENTITY;
        for k in 0..3 {
            m[12 + k] = f[2 + k].parse().unwrap();
        }
        skel.add_bone(f[0], (parent >= 0).then_some(parent as u16), m)
            .unwrap();
    }
    let hips = skel.find("mixamorig:Hips").expect("no mixamorig:Hips");

    let mut scene = Scene::new();
    let k = scene.add_skeleton(skel);
    for (name, file) in [
        ("body", format!("body_{tier}.obj")),
        ("shorts", "shorts.obj".to_string()),
        ("top", "top.obj".to_string()),
    ] {
        let mut mesh = obj::import_obj(&read(&file)).unwrap_or_else(|e| panic!("{file}: {e}"));
        let n = mesh.positions().len();
        let w = SkinWeights::from_fixed(&vec![[hips, 0, 0, 0]; n], &vec![[1.0, 0.0, 0.0, 0.0]; n])
            .unwrap();
        assert!(mesh.set_skin_weights(w).is_ok(), "{file}: skin weights");
        scene.add_object(name, mesh, Some(k));
    }
    let glb = gltf::export_glb(&scene).expect("export");
    std::fs::write(&args[2], &glb).unwrap();
    eprintln!("{}: {} bytes", args[2], glb.len());
}
