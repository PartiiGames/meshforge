//! glTF and OBJ importers on arbitrary bytes: error or valid scene, never a panic.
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
});
