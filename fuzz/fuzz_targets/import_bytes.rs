//! glTF, OBJ and STL importers on arbitrary bytes: error or valid scene, never a panic.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(s) = meshforge::io::gltf::import(data) {
        for o in &s.objects {
            if let Err(e) = o.mesh.validate() {
                panic!("invalid glTF mesh: {e:?}");
            }
        }
    }
    if let Ok(m) = meshforge::io::obj::import_obj(data) {
        if let Err(e) = m.validate() {
            panic!("invalid OBJ mesh: {e:?}");
        }
    }
    // The STL header's triangle count is checked against the file size
    // before allocating, so a lying header cannot exhaust memory.
    for weld_distance in [0.0, 1e-5, 0.25] {
        let o = meshforge::io::stl::StlOptions {
            weld_distance,
            ..Default::default()
        };
        if let Ok((m, _)) = meshforge::io::stl::import_stl(data, &o) {
            if let Err(e) = m.validate() {
                panic!("invalid STL mesh: {e:?}");
            }
        }
    }
});
