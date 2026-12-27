use meshforge::io::gltf::*;
use meshforge::ops::creature::*;
use meshforge::Scene;
fn main() {
    for a in std::env::args().skip(1) {
        // name=species[,field=value...]
        let (name, rest) = a.split_once('=').unwrap();
        let mut it = rest.split(',');
        let mut s = AnimalSpec::new(Species::parse("species", it.next().unwrap()).unwrap());
        for kv in it {
            let (k, v) = kv.split_once(':').unwrap();
            let f = || v.parse::<f32>().unwrap();
            match k {
                "leg" => s.leg_length = f(),
                "body" => s.body_length = f(),
                "girth" => s.girth = f(),
                "chest" => s.chest_depth = f(),
                "neck" => s.neck_length = f(),
                "muzzle" => s.muzzle_length = f(),
                "head" => s.head_size = f(),
                "ear" => s.ear_size = f(),
                "tail" => s.tail_length = f(),
                "eye" => s.eye_size = f(),
                "curl" => s.tail_curl = Some(f()),
                "ears" => s.ear_shape = Some(EarShape::parse(k, v).unwrap()),
                "pattern" => s.pattern = Some(CoatPattern::parse(k, v).unwrap()),
                "coat" => s.coat = Some(parse_hex_color(k, v).unwrap()),
                "coat2" => s.coat2 = Some(parse_hex_color(k, v).unwrap()),
                "seed" => s.seed = v.parse().unwrap(),
                _ => panic!("{k}"),
            }
        }
        let t = std::time::Instant::now();
        let o = animal(&s).unwrap();
        let ms = t.elapsed().as_millis();
        for (suffix, mesh) in [("", &o.mesh), ("-far", &o.far)] {
            let mut sc = Scene::new();
            let k = sc.add_skeleton(o.skeleton.clone());
            let mut mesh = mesh.clone();
            let n = mesh.face_slots();
            mesh.set_attr(meshforge::AttrDomain::Face, "material", meshforge::AttrData::I32(vec![0; n])).unwrap();
            sc.add_object("animal", mesh, Some(k));
            sc.actions = o.actions.clone();
            let opts = ExportOptions {
                materials: vec![Material { name: "coat".into(), base_color: [1.0; 4], metallic: 0.0, roughness: 0.75, base_color_texture: Some(TextureRef::new(0)), ..Default::default() }],
                images: vec![Image::embedded("coat", o.texture_png.clone())],
                ..Default::default()
            };
            let glb = export_glb_with(&sc, &opts).unwrap();
            println!("{name}{suffix}: tris {} valid {} bytes {} png {} ms {ms} speed {}", sc.objects[0].mesh.num_faces(), sc.objects[0].mesh.validate().is_ok(), glb.len(), o.texture_png.len(), o.walk_speed);
            std::fs::write(format!("out/{name}{suffix}.glb"), glb).unwrap();
        }
    }
}
