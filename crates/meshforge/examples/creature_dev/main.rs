#![allow(clippy::all)]
use meshforge::io::gltf::*;
use meshforge::ops::creature::*;
use meshforge::Scene;
mod shot;
use meshforge::math::*;
use meshforge::anim::{Path, Target, Trs};
fn skinned(o: &AnimalOutput, mesh: &meshforge::Mesh, pose: Option<(&str, f32)>) -> (Vec<Vec3>, Vec<Mat4>) {
    let n = o.skeleton.len();
    let mut trs = vec![Trs::IDENTITY; n];
    if let Some((name, f)) = pose {
        let a = o.actions.iter().find(|a| a.name == name).expect("clip");
        let t = a.duration() * f;
        for c in &a.channels {
            let Target::Joint { joint, .. } = c.target else { continue };
            let mut v = [0.0f32; 4];
            c.curve.sample(t, c.path == Path::Rotation, &mut v[..c.path.width()]);
            if c.path == Path::Rotation { trs[joint].rotation = v } else { trs[joint].translation = [v[0], v[1], v[2]] }
        }
    }
    let local: Vec<Option<Mat4>> = trs.iter().map(|t| Some(t.to_mat4())).collect();
    let m = o.skeleton.skin_matrices(&local);
    let mut p = mesh.positions().to_vec();
    meshforge::skin::skin_positions(&mut p, mesh.skin_weights().unwrap(), &m);
    (p, m)
}
fn tris(o: &AnimalOutput, mesh: &meshforge::Mesh, pose: Option<(&str, f32)>) -> Vec<shot::Tri> {
    let (p, m) = skinned(o, mesh, pose);
    let nl = mesh.attr(meshforge::AttrDomain::Corner, "normal").unwrap().as_vec3().unwrap();
    let uv = mesh.attr(meshforge::AttrDomain::Corner, "uv0").unwrap().as_vec2().unwrap();
    let w = mesh.skin_weights().unwrap();
    mesh.faces().map(|f| {
        let h: Vec<_> = mesh.face_halfedges(f).collect();
        let v = [0, 1, 2].map(|i| mesh.from_vertex(h[i]).index());
        shot::Tri { p: v.map(|i| p[i]), n: [0, 1, 2].map(|i| {
            let n = nl[h[i].index()]; let mut a = [0.0; 3];
            for k in w.get(v[i]) { let q = &m[k.bone as usize]; for j in 0..3 { a[j] += k.weight * (q[j] * n[0] + q[4 + j] * n[1] + q[8 + j] * n[2]); } }
            normalize(a) }), uv: [0, 1, 2].map(|i| uv[h[i].index()]), mat: 0 }
    }).collect()
}
fn main() {
    let views: Vec<String> = std::env::var("VIEWS").unwrap_or("side,three,face".into()).split(',').map(String::from).collect();
    let size: usize = std::env::var("SIZE").ok().and_then(|s| s.parse().ok()).unwrap_or(420);
    let mut sheet: Vec<Vec<u8>> = Vec::new();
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
            if std::env::var("GLB").is_ok() { std::fs::write(format!("out/{name}{suffix}.glb"), &glb).unwrap(); std::fs::write("out/tex.png", &o.texture_png).unwrap(); }
        }
        let tex = meshforge::io::png::decode(&o.texture_png).unwrap();
        let tex = [shot::Tex { px: tex.data.iter().map(|x| (x * 255.0 + 0.5) as u8).collect(), size: 1024, color: [1.0; 3], rough: 0.75 }];
        for v in &views {
            // [far!][walk:0.25/]view
            let (mesh, v) = match v.strip_prefix("far!") { Some(v) => (&o.far, v), None => (&o.mesh, v.as_str()) };
            let (pose, v) = match v.split_once('/') { Some((p, v)) => { let (n, f) = p.split_once(':').unwrap(); (Some((n, f.parse::<f32>().unwrap())), v) } None => (None, v) };
            let t = tris(&o, mesh, pose);
            let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
            for t in &t { for p in t.p { for i in 0..3 { lo[i] = lo[i].min(p[i]); hi[i] = hi[i].max(p[i]); } } }
            let c = scale(add(lo, hi), 0.5); let r = length(sub(hi, lo)) * 0.5;
            let hj = o.skeleton.find("head").unwrap() as usize; let b = &o.skeleton.bones[hj].bind; let hs = b[13]; let head = [0.0, b[13] + 0.03 * hs, b[14] + 0.12 * hs];
            let fk = if hs > 1.2 { 1.9 } else { 1.35 };
            let (tg, d, k) = match v {
                "side" => (c, [1.0, 0.12, 0.0], 4.3), "front" => (c, [0.0, 0.12, 1.0], 3.6), "three" => (c, [0.75, 0.42, 0.85], 4.0),
                "rear" => (c, [-0.7, 0.45, -0.9], 4.0), "top" => (c, [0.01, 1.0, 0.1], 4.3), "low" => (c, [0.8, 0.02, 0.6], 4.0),
                "face" => (head, [0.55, 0.15, 1.0], fk), "facef" => (head, [0.0, 0.08, 1.0], fk), "faces" => (head, [1.0, 0.05, 0.1], 1.7),
                "feet" => ([c[0], 0.12 * hi[1], lo[2] + 0.7 * (hi[2] - lo[2])], [0.6, 0.3, 1.0], 1.7), "far" => (c, [0.75, 0.42, 0.85], 17.0), _ => panic!("{v}") };
            sheet.push(shot::shot(&t, &tex, tg, d, k * r, size, true));
        }
    }
    let (cols, rows) = (views.len(), sheet.len() / views.len());
    let mut px = vec![0u8; cols * rows * size * size * 3];
    for (i, s) in sheet.iter().enumerate() { for y in 0..size { let o = ((i / cols * size + y) * cols * size + i % cols * size) * 3; px[o..o + size * 3].copy_from_slice(&s[y * size * 3..(y + 1) * size * 3]); } }
    let png = meshforge::io::png_encode::encode((cols * size) as u32, (rows * size) as u32, meshforge::io::png_encode::PngColor::Rgb, &px).unwrap();
    std::fs::write("out/sheet.png", png).unwrap();
}
