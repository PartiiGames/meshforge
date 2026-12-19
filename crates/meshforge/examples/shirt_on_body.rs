//! A T-shirt draped on a real body mesh (a skinned glTF wearer used as an
//! invisible collider), or on the capsule dress form for comparison, and
//! the shoulder line measured: from the neckline over the shoulder and
//! down the sleeve, the largest turn between 1 cm steps, concave turns and
//! any dip below the chord from the neck to the shoulder top, for the shirt
//! and for the body along the same rays (`support/shirt_body.rs`).
//!
//! ```sh
//! cargo run --release --example shirt_on_body [--features rayon] -- (--body BODY.glb | --capsule)
//!     [--out DIR] [--name NAME] [--verts 6000] [--arm-deg file|40] [--fit-neck 1] [--drop-material hair[,..]]
//!     [--arm-bones L,R] [--elbow-bones L,R] [--fit-sleeves 1] [--sleeve-ease 1.2] [--grow-from 0.5] [--grow-from-arms 0.5]
//!     [--armhole-scale 1.2] [--cap-height 14] [--shoulder-drop 4.5] [--shoulder-inset 0.5] [--arm-clear 0] [--self-collision 1] [--substeps N] [--dump 0] [--inflate 0] [--smooth 0] [--web 1] [--web-radius 6] [--self-exclusion rings|rest] [--untangle 0] [--grow-frames 40] [--arms-first 0] [--loose-frames 45] [--settle-frames 60] [--max-frames 240] [--dz 0,2,-2,4,-4]
//! ```
//!
//! `--body`: the wearer, Y up, facing +Z, its left on +X, skinned (the
//! upper-arm bones, mixamo names by default, are turned so the arms hang
//! `--arm-deg` below horizontal straight out to the sides; faces of
//! materials named `--drop-material` are left out). The shirt is sized
//! from the body, sewn on a capsule of the same sizes, moved onto the body
//! by the shoulder joints and lifted out of the body shrunk towards its
//! skeleton (`--grow-from`, the arms `--grow-from-arms`); with
//! `--fit-sleeves 1` the capsule's arms are as thick as the real arms'
//! reach, along their middle (not their bones), and the cuff is that
//! reach plus `--sleeve-ease` cm. The body grows back to full size over
//! `--grow-frames` frames (`--arms-first 1`: the arms in the first half,
//! the rest in the second), pushing the shirt out, and the shirt hangs on it
//! with its flat pattern as the rest and no pins. `--capsule`: the walker's default
//! capsule body (`CapsuleBody`, `tshirt_for`), hung the same way.
//!
//! Prints one JSON line (sizes, lift, frames, strain, poke-through,
//! crossings, the worst shoulder numbers, time); `--out DIR` also writes
//! `result.json` (that plus every profile's outline), `shirt.obj` (the
//! draped shirt) and `shirt_placed.obj`. The body itself is never written.

use meshforge::math::Point3;
use meshforge::ops::cloth::{ClothCollider, SelfExclusion};
use meshforge::ops::garment::walker::{self, CapsuleBody};
use std::time::Instant;

#[path = "support/shirt_body.rs"]
mod shirt_body;
use shirt_body::*;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut body_path: Option<String> = None;
    let mut capsule = false;
    let mut out: Option<String> = None;
    let mut name = String::new();
    let mut verts = 6000u32;
    let mut lo = LoadOptions::default();
    let mut d = DrapeOptions::default();
    let mut po = PlaceOptions::default();
    let mut grow_arms: Option<f32> = None;
    let mut dump = false;
    let mut smooth = 0usize;
    let mut web = true;
    let mut webs = ArmpitWebs::default();
    let mut raw_body: Option<ClothCollider> = None;
    let raw_pos: Vec<Point3>;
    let raw_tris: Vec<[u32; 3]>;
    let mut dzs = vec![0.0f32, 0.02, -0.02, 0.04, -0.04];
    let mut k = 1;
    while k < a.len() {
        let flag = a[k].as_str();
        if flag == "--capsule" {
            capsule = true;
            k += 1;
            continue;
        }
        let v = a.get(k + 1).unwrap_or_else(|| panic!("{flag} needs a value")).clone();
        let pair = |v: &str| -> [String; 2] {
            let p: Vec<&str> = v.split(',').collect();
            assert!(p.len() == 2, "{flag} takes LEFT,RIGHT");
            [p[0].to_string(), p[1].to_string()]
        };
        match flag {
            "--body" => body_path = Some(v),
            "--out" => out = Some(v),
            "--name" => name = v,
            "--verts" => verts = v.parse().unwrap(),
            "--arm-deg" => lo.arm_deg = if v == "file" { None } else { Some(v.parse().unwrap()) },
            "--fit-neck" => po.fit_neck = v != "0",
            "--drop-material" => lo.drop_materials = v.split(',').map(String::from).collect(),
            "--arm-bones" => lo.arm_bones = pair(&v),
            "--elbow-bones" => lo.elbow_bones = pair(&v),
            "--grow-from" => d.grow_from.0 = v.parse().unwrap(),
            "--grow-from-arms" => grow_arms = Some(v.parse().unwrap()),
            "--fit-sleeves" => po.fit_sleeves = v != "0",
            "--sleeve-ease" => po.sleeve_ease = v.parse::<f32>().unwrap() / 100.0,
            "--arms-first" => d.arms_first = v != "0",
            "--armhole-scale" => po.armhole_scale = v.parse().unwrap(),
            "--cap-height" => po.cap_height = if v == "pattern" { None } else { Some(v.parse::<f32>().unwrap() / 100.0) },
            "--shoulder-drop" => po.shoulder_drop = Some(v.parse::<f32>().unwrap() / 100.0),
            "--shoulder-inset" => po.shoulder_inset = if v == "walker" { None } else { Some(v.parse().unwrap()) },
            "--arm-clear" => po.arm_clear = v.parse::<f32>().unwrap() / 100.0,
            "--self-collision" => d.cloth.self_collision = v != "0",
            "--substeps" => d.cloth.substeps = v.parse().unwrap(),
            "--dump" => dump = v != "0",
            "--inflate" => po.inflate = v != "0",
            "--smooth" => smooth = v.parse().unwrap(),
            "--web" => web = v != "0",
            "--self-exclusion" => {
                d.cloth.self_exclusion = match v.as_str() {
                    "rest" => SelfExclusion::Rest,
                    "rings" => SelfExclusion::Rings,
                    _ => panic!("--self-exclusion rest|rings"),
                }
            }
            "--untangle" => d.untangle = v != "0",
            "--web-radius" => webs.radius = v.parse::<f32>().unwrap() / 100.0,
            "--grow-frames" => d.grow_frames = v.parse().unwrap(),
            "--loose-frames" => d.loose_frames = v.parse().unwrap(),
            "--settle-frames" => d.settle_frames = v.parse().unwrap(),
            "--max-frames" => d.max_frames = v.parse().unwrap(),
            "--dz" => dzs = v.split(',').map(|x| x.parse::<f32>().unwrap() / 100.0).collect(),
            _ => panic!("unknown option {flag}"),
        }
        k += 2;
    }
    assert!(capsule != body_path.is_some(), "give --body BODY.glb or --capsule");
    d.grow_from.1 = grow_arms.unwrap_or(d.grow_from.0);
    po.grow_from = d.grow_from;
    let t0 = Instant::now();
    let mut arm_deg = lo.arm_deg.unwrap_or(walker::REST_ARM_DEG);
    let mut anchors = None;
    let mut neck_json = String::from("null");
    let mut neck_width = walker::BodyParams::default().tshirt_params(verts).neck_width;
    // The body (collider triangles, static), its shoulder joints, the shirt
    // as placed, and a JSON fragment of the setup.
    let (cols, body_pos, body_tris, shoulders, g, placed, setup, grow) = if let Some(path) = &body_path {
        if name.is_empty() {
            name = path.clone();
        }
        let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let mut b = load_body(&bytes, &lo).unwrap_or_else(|e| panic!("{path}: {e}"));
        let m = measure(&b);
        arm_deg = b.arm_deg;
        anchors = body_anchors(&b, &m);
        neck_json = format!(
            "{{\"collar_half\":{},\"neck_side\":[{},{}],\"neck_front\":{},\"shoulder_sockets\":{}}}",
            m.collar_half.map_or("null".into(), |c| num(c, 3)),
            num(m.neck_side[0], 3),
            num(m.neck_side[1], 3),
            b.socket("socket_neck_front").map_or("null".into(), |p| format!("[{},{},{}]", num(p[0], 3), num(p[1], 3), num(p[2], 3))),
            anchors.map_or("null".into(), |a| format!("[[{},{},{}],[{},{},{}]]", num(a[1][0][0], 3), num(a[1][0][1], 3), num(a[1][0][2], 3), num(a[1][1][0], 3), num(a[1][1][1], 3), num(a[1][1][2], 3)))
        );
        raw_body = Some(ClothCollider::from_triangles(b.positions.clone(), b.triangles.clone()).expect("body has triangles"));
        raw_pos = b.positions.clone();
        raw_tris = b.triangles.clone();
        if smooth > 0 {
            b.positions = taubin(&b.positions, &b.triangles, smooth);
        }
        if web {
            b = b.with_armpit_webs(&webs);
        }
        let col = ClothCollider::from_triangles(b.positions.clone(), b.triangles.clone()).expect("body has triangles");
        let (g, bp, lift) = place_on_body(&b, &m, verts, arm_deg, &po).unwrap_or_else(|e| panic!("{path}: placing the shirt: {e}"));
        neck_width = shirt_params(&m, &bp, verts, &po).neck_width;
        let setup = format!(
            "\"body_triangles\":{},\"dropped_triangles\":{},\"closed\":{},\"arm_deg_in_file\":[{},{}],\"measured\":{{\"height\":{},\"chest\":{},\"waist\":{},\"arm_girth\":{},\"shoulder_width\":{},\"arm_reach\":{},\"arm_centre\":[[{},{},{}],[{},{},{}]]}},\"fit_sleeves\":{},\"cuff\":{},\"sleeve_width\":{},\"capsule\":{{\"height\":{},\"chest\":{},\"waist\":{},\"arm_girth\":{},\"shoulder_width\":{}}},\"lift\":{{\"inside_before\":{},\"lifted\":{},\"max_move_mm\":{},\"inside_after\":{}}}",
            b.triangles.len(),
            b.dropped_triangles,
            col.is_closed(),
            num(b.arm_deg_in_file[0], 1),
            num(b.arm_deg_in_file[1], 1),
            num(m.height, 3),
            num(m.chest, 3),
            num(m.waist, 3),
            num(m.arm_girth, 3),
            num(m.shoulder_width, 3),
            num(m.arm_reach, 4),
            num(m.arm_centre[0][0], 4),
            num(m.arm_centre[0][1], 4),
            num(m.arm_centre[0][2], 4),
            num(m.arm_centre[1][0], 4),
            num(m.arm_centre[1][1], 4),
            num(m.arm_centre[1][2], 4),
            po.fit_sleeves,
            num(shirt_params(&m, &bp, verts, &po).cuff, 3),
            num(sleeve_width(&g), 3),
            num(bp.height, 3),
            num(bp.chest, 3),
            num(bp.waist, 3),
            num(bp.arm_girth, 3),
            num(bp.shoulder_width, 3),
            lift.inside_before,
            lift.lifted,
            num(lift.max_move * 1e3, 1),
            lift.inside_after
        );
        let placed = g.positions.clone();
        let grow = if po.inflate { None } else { Some(b.clone()) };
        (vec![col], raw_pos.clone(), raw_tris.clone(), b.shoulders, g, placed, setup, grow)
    } else {
        if name.is_empty() {
            name = "capsule".into();
        }
        let mut cap = CapsuleBody::new(&walker::BodyParams::default()).unwrap();
        cap.set_rest_arms(arm_deg);
        let g = walker::tshirt_on(&cap, &cap.params().tshirt_params(verts), arm_deg).unwrap_or_else(|e| panic!("capsule: {e}"));
        let posed = cap.posed(&cap.rest_joints(), 1.0);
        let mut cols = Vec::new();
        let (mut bp, mut bt): (Vec<Point3>, Vec<[u32; 3]>) = (Vec::new(), Vec::new());
        for (part, x) in cap.parts().iter().zip(&posed) {
            cols.push(ClothCollider::from_triangles(x.clone(), part.triangles.clone()).unwrap());
            let off = bp.len() as u32;
            bp.extend_from_slice(x);
            bt.extend(part.triangles.iter().map(|t| t.map(|v| v + off)));
        }
        let p = cap.params();
        let setup = format!(
            "\"capsule\":{{\"height\":{},\"chest\":{},\"waist\":{},\"arm_girth\":{},\"shoulder_width\":{}}}",
            num(p.height, 3),
            num(p.chest, 3),
            num(p.waist, 3),
            num(p.arm_girth, 3),
            num(p.shoulder_width, 3)
        );
        let placed = g.positions.clone();
        (cols, bp, bt, cap.shoulder_joints(), g, placed, setup, None)
    };
    let setup_ms = t0.elapsed().as_secs_f64() * 1e3;
    let refs: Vec<&ClothCollider> = cols.iter().collect();
    let t1 = Instant::now();
    let dr = drape(&g, &placed, &refs, grow.as_ref(), &d).unwrap_or_else(|e| panic!("{name}: drape: {e}"));
    let drape_ms = t1.elapsed().as_secs_f64() * 1e3;
    let mut profs = shoulder_profiles((&dr.positions, &g.triangles), (&body_pos, &body_tris), shoulders, arm_deg, &dzs, 0.01, anchors);
    seam_corners(&mut profs, &dr.positions, &armhole_edges(&g), shoulders);
    // Within 2 cm of the joints' plane: the worst turn anywhere, at the
    // armhole seam, and the dip.
    let near = |f: &dyn Fn(&ShoulderProfile) -> f32| profs.iter().filter(|p| p.dz.abs() <= 0.0201).map(f).fold(0.0f32, f32::max);
    let near2 = format!(
        "\"turn_2cm_deg\":{},\"seam_turn_2cm_deg\":{},\"dip_2cm_mm\":{},\"start_panels_ss_sb_bb\":[{},{},{}]",
        num(near(&|p| p.shirt.max_turn_deg), 1),
        num(near(&|p| p.seam_turn_deg), 1),
        num(near(&|p| p.shirt.dip) * 1e3, 2),
        dr.start_panels[0],
        dr.start_panels[1],
        dr.start_panels[2]
    );
    let worst = |f: &dyn Fn(&ProfileStats) -> f32, shirt: bool| {
        profs.iter().map(|p| f(if shirt { &p.shirt } else { &p.body })).fold(0.0f32, f32::max)
    };
    let praw = raw_body.as_ref().map_or((dr.poke_through, dr.max_inside), |c| pokes(&dr.positions, c));
    let short = profs.iter().filter(|p| p.shirt.length < 0.15).count();
    let r = &dr.report;
    let summary = format!(
        "\"name\":\"{}\",{near2},\"verts\":{},\"triangles\":{},\"arm_deg\":{},\"neck\":{neck_json},\"neck_width\":{},{setup},\"frames\":{},\"rest_frame\":{},\"max_strain\":{},\"p95_strain\":{},\"placed_strain\":{},\"penetrations\":{},\"max_penetration_mm\":{},\"poke_through_1mm\":{},\"max_inside_mm\":{},\"smooth\":{},\"poke_raw_1mm\":{},\"max_inside_raw_mm\":{},\"crossings\":{},\"crossings_start_half_grown_loose_end\":[{},{},{},{},{}],\"crossing_panels_ss_sb_bb\":[{},{},{}],\"self_collision_radius_mm\":{},\"shoulders\":[[{},{},{}],[{},{},{}]],\"short_profiles\":{},\"shirt_max_turn_deg\":{},\"shirt_max_concave_deg\":{},\"shirt_dip_mm\":{},\"shirt_dip_rise_mm\":{},\"body_max_turn_deg\":{},\"body_max_concave_deg\":{},\"body_dip_mm\":{},\"body_dip_rise_mm\":{},\"self_exclusion\":\"{:?}\",\"untangle\":{},\"ms_per_frame\":{:.1},\"setup_ms\":{:.0},\"drape_ms\":{:.0}",
        name.replace('\\', "/").replace('"', "'"),
        g.positions.len(),
        g.triangles.len(),
        num(arm_deg, 1),
        num(neck_width, 3),
        dr.frames,
        dr.rest_frame.map_or("null".into(), |f| f.to_string()),
        num(r.max_strain, 4),
        num(r.p95_strain, 4),
        num(g.placed_strain, 4),
        r.penetrations,
        num(r.max_penetration * 1e3, 2),
        dr.poke_through,
        num(dr.max_inside * 1e3, 2),
        smooth,
        praw.0,
        num(praw.1 * 1e3, 2),
        dr.crossings,
        dr.crossings_track[0],
        dr.crossings_track[1],
        dr.crossings_track[2],
        dr.crossings_track[3],
        dr.crossings_track[4],
        dr.crossing_panels[0],
        dr.crossing_panels[1],
        dr.crossing_panels[2],
        dr.self_collision_radius.map_or("null".into(), |r| num(r * 1e3, 2)),
        num(shoulders[0][0], 4),
        num(shoulders[0][1], 4),
        num(shoulders[0][2], 4),
        num(shoulders[1][0], 4),
        num(shoulders[1][1], 4),
        num(shoulders[1][2], 4),
        short,
        num(worst(&|s| s.max_turn_deg, true), 2),
        num(worst(&|s| s.max_concave_deg, true), 2),
        num(worst(&|s| s.dip, true) * 1e3, 2),
        num(worst(&|s| s.dip_rise, true) * 1e3, 2),
        num(worst(&|s| s.max_turn_deg, false), 2),
        num(worst(&|s| s.max_concave_deg, false), 2),
        num(worst(&|s| s.dip, false) * 1e3, 2),
        num(worst(&|s| s.dip_rise, false) * 1e3, 2),
        d.cloth.self_exclusion,
        dr.untangled.as_ref().map_or("null".into(), |(u, ms)| format!(
            "{{\"before\":{},\"after\":{},\"complete\":{},\"rounds\":{},\"moved\":{},\"max_move_mm\":{},\"ms\":{:.0}}}",
            u.before,
            u.after,
            u.complete,
            u.rounds,
            u.moved,
            num(u.max_move * 1e3, 1),
            ms
        )),
        (drape_ms - dr.untangled.as_ref().map_or(0.0, |u| u.1)) / dr.frames.max(1) as f64,
        setup_ms,
        drape_ms
    );
    let smap = strain_map(&g, &dr.positions, &dr.report.worst_edges);
    let smap_json: Vec<String> = smap
        .iter()
        .zip(REGIONS)
        .map(|(m, n)| format!(
            "\"{n}\":{{\"edges\":{},\"worst\":{},\"at\":[{},{},{}],\"p95\":{},\"over_0.4\":{},\"over_0.5\":{}}}",
            m.edges,
            num(m.worst, 3),
            num(m.at[0], 3),
            num(m.at[1], 3),
            num(m.at[2], 3),
            num(m.p95, 3),
            m.over_04,
            m.over_05
        ))
        .collect();
    let cmap: Vec<String> = crossing_map(&g, &dr.pairs).iter().map(|&(a, b, c)| format!("[\"{}\",\"{}\",{c}]", REGIONS[a], REGIONS[b])).collect();
    let summary = format!("{summary},\"strain_map\":{{{}}},\"crossing_map\":[{}]", smap_json.join(","), cmap.join(","));
    println!("{{{summary}}}");
    if let Some(dir) = out {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(format!("{dir}/result.json"), format!(
                "{{{summary},\"crossing_at\":[{}],\"poke_at\":[{}],\"profiles\":{}}}\n",
                dr.crossing_at.iter().map(|p| format!("[{},{},{}]", num(p[0], 3), num(p[1], 3), num(p[2], 3))).collect::<Vec<_>>().join(","),
                dr.poke_at.iter().map(|(p, d)| format!("[{},{},{},{}]", num(p[0], 3), num(p[1], 3), num(p[2], 3), num(*d * 1e3, 1))).collect::<Vec<_>>().join(","),
                profiles_json(&profs)
            )).unwrap();
        std::fs::write(format!("{dir}/shirt.obj"), obj(&dr.positions, &g.triangles)).unwrap();
        std::fs::write(format!("{dir}/shirt_placed.obj"), obj(&placed, &g.triangles)).unwrap();
        // Panel of each shirt.obj face (0 front, 1 back, 2-3 sleeves).
        std::fs::write(format!("{dir}/face_panel.txt"), g.sewn.triangle_panel.iter().map(|p| p.to_string()).collect::<Vec<_>>().join("\n") + "\n").unwrap();
        if dump {
            std::fs::write(format!("{dir}/shirt_half.obj"), obj(&dr.stages[0], &g.triangles)).unwrap();
            std::fs::write(format!("{dir}/shirt_grown.obj"), obj(&dr.stages[1], &g.triangles)).unwrap();
            let ps: Vec<String> = dr.pairs.iter().map(|p| format!("[{},{}]", p[0], p[1])).collect();
            std::fs::write(format!("{dir}/pairs.json"), format!("[{}]\n", ps.join(","))).unwrap();
        }
    }
}
