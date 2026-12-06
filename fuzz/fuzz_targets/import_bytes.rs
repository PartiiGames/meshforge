//! glTF (geometry, materials and images), OBJ and STL importers on arbitrary
//! bytes: error or valid scene, never a panic.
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
    // Materials and images: error or a set whose texture references all
    // point at images it holds and could read (a broken image only costs
    // its textures, with a warning); re-exporting it must not fail on them.
    if let Ok(set) = meshforge::io::gltf::read_material_set(data, None) {
        for m in &set.materials {
            for t in m.textures().into_iter().flatten() {
                assert!(
                    t.image < set.images.len(),
                    "dangling texture image {}",
                    t.image
                );
                // Unreadable images are placeholders no texture may use.
                let im = &set.images[t.image];
                assert!(
                    im.data.is_some() || im.uri.is_some(),
                    "texture uses an unreadable image {}",
                    t.image
                );
            }
        }
        let _ = meshforge::io::image::sniff(data);
        let mut cube = meshforge::Mesh::cube(1.0);
        let n = cube.face_slots();
        let k = set.materials.len().min(2) as i32;
        let _ = cube.set_attr(
            meshforge::AttrDomain::Face,
            meshforge::attr::MATERIAL,
            meshforge::AttrData::I32(
                (0..n as i32)
                    .map(|f| if k > 0 { f % k } else { -1 })
                    .collect(),
            ),
        );
        let opts = meshforge::io::gltf::ExportOptions {
            materials: set.materials,
            images: set.images,
            ..Default::default()
        };
        meshforge::io::gltf::export_glb_with(&meshforge::Scene::from_mesh("c", cube), &opts)
            .expect("re-export of a read material set");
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
