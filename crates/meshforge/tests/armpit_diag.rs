//! DIAG (diag-armpit branch, not for merge): the back-of-armpit rows'
//! attachment, raw heat and weights after each pass (design §20.9.1),
//! printed by the solver's MF_DIAG_* hooks. `ARMPIT_FILES`:
//! "label=path@x,y,z|x,y,z;…" (probe points in body units).
use meshforge::io::gltf::{import_with, ImportOptions};
use meshforge::weights::{auto_weights_with, AutoWeightsOptions, TriMeshRef};

#[test]
fn armpit_diag() {
    let Ok(spec) = std::env::var("ARMPIT_FILES") else { return };
    for f in spec.split(';').filter(|x| !x.is_empty()) {
        let (lp, pts) = f.split_once('@').expect("label=path@points");
        let (label, path) = lp.split_once('=').expect("label=path");
        let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let (scene, _) = import_with(&bytes, &ImportOptions::default(), None).unwrap();
        let o = scene.objects.iter().find(|o| o.mesh.skin_weights().is_some()).unwrap();
        let skel = scene.skeletons[o.skeleton.unwrap()].clone();
        let m = &o.mesh;
        let mut idx = Vec::new();
        for fc in m.faces() {
            let vs: Vec<u32> = m.face_vertices(fc).map(|v| v.index() as u32).collect();
            for t in 1..vs.len() - 1 {
                idx.extend_from_slice(&[vs[0], vs[t], vs[t + 1]]);
            }
        }
        let pos = m.positions().to_vec();
        eprintln!("DIAG ======== {label}");
        std::env::set_var("MF_DIAG_P", pts.replace('|', ";"));
        // DIAG_OPTS=runtime: hlab's shipping options (`for_correctives_runtime`)
        let opts = match std::env::var("DIAG_OPTS").as_deref() {
            Ok("runtime") => AutoWeightsOptions::for_correctives_runtime(),
            _ => AutoWeightsOptions::default(),
        };
        let out = auto_weights_with(&TriMeshRef::new(&pos, &idx), &skel, &opts).unwrap();
        std::env::remove_var("MF_DIAG_P");
        eprintln!("DIAG done {label}: {} rows", out.weights.len());
    }
}
