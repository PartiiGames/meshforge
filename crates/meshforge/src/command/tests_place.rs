//! `place`, `align` and `check_contacts` through the command API, on
//! synthetic scenes: a house on uneven terrain, a lid on a box, a bridge
//! deck across two banks with rails, and the floating-part lint.

use super::*;
use crate::io::base64;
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
    let out = run(s, cmd.clone());
    assert_eq!(out["ok"], false, "command {cmd} should fail: {out}");
    out["error"].clone()
}

fn bbox(s: &Session, name: &str) -> ([f32; 3], [f32; 3]) {
    let o = s.objects.iter().find(|o| o.name == name).unwrap();
    let b = o.evaluated().bounding_box().unwrap();
    (b.min, b.max)
}

fn cube(s: &mut Session, name: &str, size: [f32; 3], center: [f32; 3]) {
    ok(
        s,
        json!({"op":"create_primitive","kind":"cube","name":name,"size":size,"center":center}),
    );
}

/// A heightfield over [-5, 5]^2: `n` cells a side, triangles facing up
/// (diagonal from (i, j) to (i+1, j+1)).
struct Terrain {
    n: usize,
    h: Vec<f32>,
}

impl Terrain {
    fn new(n: usize) -> Terrain {
        let mut h = Vec::new();
        for j in 0..=n {
            for i in 0..=n {
                let (x, z) = Terrain::xz(n, i, j);
                h.push(0.15 * x + 0.05 * z + 0.3 * (x * 1.3).sin() * (z * 0.9).cos());
            }
        }
        Terrain { n, h }
    }

    fn xz(n: usize, i: usize, j: usize) -> (f32, f32) {
        let s = 10.0 / n as f32;
        (-5.0 + s * i as f32, -5.0 + s * j as f32)
    }

    fn obj(&self) -> String {
        let n = self.n;
        let mut t = String::new();
        for j in 0..=n {
            for i in 0..=n {
                let (x, z) = Terrain::xz(n, i, j);
                t.push_str(&format!("v {x} {} {z}\n", self.h[j * (n + 1) + i]));
            }
        }
        let id = |i: usize, j: usize| j * (n + 1) + i + 1;
        for j in 0..n {
            for i in 0..n {
                let (a, b, c, d) = (id(i, j), id(i + 1, j), id(i + 1, j + 1), id(i, j + 1));
                t.push_str(&format!("f {a} {c} {b}\nf {a} {d} {c}\n"));
            }
        }
        t
    }

    /// Height of the surface at (x, z), interpolated like the triangles.
    fn at(&self, x: f32, z: f32) -> f32 {
        let n = self.n;
        let s = 10.0 / n as f32;
        let gx = ((x + 5.0) / s).clamp(0.0, n as f32 - 1e-4);
        let gz = ((z + 5.0) / s).clamp(0.0, n as f32 - 1e-4);
        let (i, j) = (gx.floor() as usize, gz.floor() as usize);
        let (fx, fz) = (gx - i as f32, gz - j as f32);
        let hh = |i: usize, j: usize| self.h[j * (n + 1) + i];
        let (ha, hb, hc, hd) = (hh(i, j), hh(i + 1, j), hh(i + 1, j + 1), hh(i, j + 1));
        if fx >= fz {
            ha + (hb - ha) * (fx - fz) + (hc - ha) * fz
        } else {
            ha + (hd - ha) * (fz - fx) + (hc - ha) * fx
        }
    }

    /// Lowest and highest surface over the rectangle: its sides sampled
    /// densely plus every surface vertex inside.
    fn range(&self, lo: [f32; 2], hi: [f32; 2]) -> (f32, f32) {
        let mut mn = f32::INFINITY;
        let mut mx = f32::NEG_INFINITY;
        let mut see = |h: f32| {
            mn = mn.min(h);
            mx = mx.max(h);
        };
        let k = 2000;
        for q in 0..=k {
            let f = q as f32 / k as f32;
            let x = lo[0] + (hi[0] - lo[0]) * f;
            let z = lo[1] + (hi[1] - lo[1]) * f;
            see(self.at(x, lo[1]));
            see(self.at(x, hi[1]));
            see(self.at(lo[0], z));
            see(self.at(hi[0], z));
        }
        for j in 0..=self.n {
            for i in 0..=self.n {
                let (x, z) = Terrain::xz(self.n, i, j);
                if x > lo[0] && x < hi[0] && z > lo[1] && z < hi[1] {
                    see(self.h[j * (self.n + 1) + i]);
                }
            }
        }
        (mn, mx)
    }
}

fn import_terrain(s: &mut Session, t: &Terrain) {
    ok(
        s,
        json!({"op":"import_obj","name":"terrain","data":base64::encode(t.obj().as_bytes())}),
    );
}

#[test]
fn house_on_uneven_terrain_has_no_floating_corner_and_is_sunk() {
    let mut s = Session::new();
    let t = Terrain::new(40);
    import_terrain(&mut s, &t);
    cube(&mut s, "house", [2.0, 1.5, 2.4], [0.7, 4.0, 0.4]);
    let r = ok(
        &mut s,
        json!({"op":"place","object":"house","on":"terrain","sink":0.03}),
    );
    let p = &r["placement"];
    assert_eq!(p["on"], json!(["terrain"]), "{r}");
    let (lo, hi) = bbox(&s, "house");
    let (gmin, gmax) = t.range([lo[0], lo[2]], [hi[0], hi[2]]);
    // The base is exactly `sink` under the lowest ground of the footprint,
    // so no corner (and no point of the floor) floats.
    assert!(
        (lo[1] - (gmin - 0.03)).abs() < 2e-4,
        "base {} lowest ground {gmin}",
        lo[1]
    );
    for (x, z) in [
        (lo[0], lo[2]),
        (hi[0], lo[2]),
        (hi[0], hi[2]),
        (lo[0], hi[2]),
    ] {
        assert!(t.at(x, z) >= lo[1] + 0.03 - 2e-4, "corner ({x},{z}) floats");
    }
    let embed = p["embed_max"].as_f64().unwrap() as f32;
    assert!(
        (embed - (gmax - gmin + 0.03)).abs() < 2e-3,
        "{embed} vs {}",
        gmax - gmin
    );
    let gap = p["gap_closed"].as_f64().unwrap() as f32;
    assert!((gap - (4.0 - 0.75 - gmin)).abs() < 2e-4, "{gap}");
    assert!((p["sink"].as_f64().unwrap() - 0.03).abs() < 1e-7);
    assert!(!p["contact_points"].as_array().unwrap().is_empty());
    // Moved straight down; footprint unchanged.
    assert_eq!(p["moved"][0], 0.0);
    assert_eq!(p["moved"][2], 0.0);
    assert!((hi[0] - lo[0] - 2.0).abs() < 1e-5);
    // Undo restores it.
    ok(&mut s, json!({"op":"undo"}));
    assert!((bbox(&s, "house").0[1] - 3.25).abs() < 1e-6);
    ok(&mut s, json!({"op":"redo"}));
    // first contact: rests on the highest ground instead (corners float).
    cube(&mut s, "shed", [1.0, 1.0, 1.0], [-2.0, 4.0, -2.0]);
    ok(
        &mut s,
        json!({"op":"place","object":"shed","on":"terrain","contact":"first"}),
    );
    let (lo, hi) = bbox(&s, "shed");
    let (_, gmax) = t.range([lo[0], lo[2]], [hi[0], hi[2]]);
    assert!((lo[1] - gmax).abs() < 2e-4, "{} vs {gmax}", lo[1]);
    // The lint: the house is in the ground, nothing floats.
    let c = ok(
        &mut s,
        json!({"op":"check_contacts","ground":"terrain","require":{"floating":0}}),
    );
    assert_eq!(c["contacts"]["ground"], "terrain");
    assert!(c["contacts"].get("floating").is_none(), "{c}");
}

#[test]
fn place_at_and_align_normal_tilt_onto_a_slope() {
    let mut s = Session::new();
    // A plane sloping 0.2 per unit along x.
    let obj = "v -5 -1 -5\nv 5 1 -5\nv 5 1 5\nv -5 -1 5\nf 1 3 2\nf 1 4 3\n";
    ok(
        &mut s,
        json!({"op":"import_obj","name":"slope","data":base64::encode(obj.as_bytes())}),
    );
    cube(&mut s, "rock", [0.4, 0.4, 0.4], [0.0, 3.0, 0.0]);
    let r = ok(
        &mut s,
        json!({"op":"place","object":"rock","on":"slope","at":[2,1],"align_normal":true}),
    );
    let deg = r["placement"]["rotation_deg"].as_f64().unwrap();
    let want = (0.2f64).atan().to_degrees();
    assert!((deg - want).abs() < 1e-3, "{deg} vs {want}");
    let (lo, hi) = bbox(&s, "rock");
    let c = [(lo[0] + hi[0]) / 2.0, (lo[2] + hi[2]) / 2.0];
    assert!(
        (c[0] - 2.0).abs() < 0.05 && (c[1] - 1.0).abs() < 1e-4,
        "{c:?}"
    );
    // Tilted flat on the slope: every bottom corner on the plane.
    let o = s.objects.iter().find(|o| o.name == "rock").unwrap();
    let mut on_plane = 0;
    for v in o.mesh.vertices() {
        let p = o.mesh.position(v);
        let ground = 0.2 * p[0];
        assert!(p[1] >= ground - 1e-4, "{p:?} below the slope");
        if (p[1] - ground).abs() < 1e-4 {
            on_plane += 1;
        }
    }
    assert_eq!(on_plane, 4);
}

#[test]
fn lid_aligned_on_a_box() {
    let mut s = Session::new();
    cube(&mut s, "box", [1.0, 1.0, 1.0], [0.0, 0.5, 0.0]);
    cube(&mut s, "lid", [1.1, 0.1, 1.1], [3.0, 4.0, 1.0]);
    let r = ok(
        &mut s,
        json!({"op":"align","object":"lid","to":"box","axis":"y","mode":"min","target_mode":"max"}),
    );
    assert_eq!(r["placement"]["on"], json!(["box"]));
    ok(
        &mut s,
        json!({"op":"align","object":"lid","to":"box","axis":"x"}),
    );
    ok(
        &mut s,
        json!({"op":"align","object":"lid","to":"box","axis":"z","offset":0.0}),
    );
    let (lo, hi) = bbox(&s, "lid");
    assert!((lo[1] - 1.0).abs() < 1e-6, "{lo:?}");
    assert!((lo[0] + hi[0]).abs() < 1e-6 && (lo[2] + hi[2]).abs() < 1e-6);
    let c = ok(
        &mut s,
        json!({"op":"check_contacts","require":{"floating":0}}),
    );
    assert_eq!(c["contacts"]["contact"], 1, "{c}");
    assert_eq!(c["contacts"]["pairs"][0]["kind"], "contact");
    // place gives the same: the lid's overhanging corners miss the box.
    ok(
        &mut s,
        json!({"op":"transform","object":"lid","target":"object","translate":[0,2,0]}),
    );
    let r = ok(&mut s, json!({"op":"place","object":"lid","on":"box"}));
    assert_eq!(r["placement"]["missed"], 4, "{r}");
    assert_eq!(r["warnings"].as_array().unwrap().len(), 1, "{r}");
    assert!((bbox(&s, "lid").0[1] - 1.0).abs() < 1e-6);
    // Errors say how to fix them.
    let e = err(
        &mut s,
        json!({"op":"align","object":"lid","to":"lid","axis":"y"}),
    );
    assert_eq!(e["field"], "to");
    let e = err(
        &mut s,
        json!({"op":"align","object":"lid","to":"box","axis":"w"}),
    );
    assert_eq!(e["code"], "parse");
}

/// Two banks, a deck across them, rails on the deck.
fn bridge(s: &mut Session) {
    cube(s, "bank_l", [2.0, 1.0, 4.0], [-2.5, 0.5, 0.0]);
    cube(s, "bank_r", [2.0, 1.0, 4.0], [2.5, 0.5, 0.0]);
    cube(s, "deck", [4.0, 0.2, 1.5], [0.3, 3.0, 0.2]);
    cube(s, "rail_left", [4.0, 0.5, 0.05], [0.0, 5.0, 0.0]);
    cube(s, "rail_right", [4.0, 0.5, 0.05], [0.0, 5.0, 0.0]);
}

#[test]
fn bridge_deck_between_banks_with_rails() {
    let mut s = Session::new();
    bridge(&mut s);
    let r = ok(
        &mut s,
        json!({"op":"place","object":"deck","on":["bank_l","bank_r"],"at":[0,0]}),
    );
    // Over the river nothing is under the deck; its corners are on banks.
    assert!(r["placement"].get("missed").is_none(), "{r}");
    let (lo, _) = bbox(&s, "deck");
    assert!((lo[1] - 1.0).abs() < 1e-6, "{lo:?}");
    for (rail, z) in [("rail_left", -0.7), ("rail_right", 0.7)] {
        ok(
            &mut s,
            json!({"op":"place","object":rail,"on":"deck","at":[0,z]}),
        );
        let (lo, hi) = bbox(&s, rail);
        assert!((lo[1] - 1.2).abs() < 1e-6, "{rail} {lo:?}");
        assert!(((lo[2] + hi[2]) / 2.0 - z).abs() < 1e-6);
    }
    let c = ok(
        &mut s,
        json!({"op":"check_contacts","require":{"floating":0}}),
    );
    let k = &c["contacts"];
    assert_eq!(k["ground"], "y=0");
    assert_eq!(k["objects"], 5);
    assert_eq!(k["contact"], 4, "{c}");
    assert_eq!(k["intersecting"], 0, "{c}");
    // Brief replies keep the counts, drop the pair list.
    let b = ok(&mut s, json!({"op":"check_contacts","reply":"brief"}));
    assert!(b["contacts"].get("pairs").is_none(), "{b}");
    assert_eq!(b["contacts"]["contact"], 4);
}

#[test]
fn lint_finds_a_floating_rail_and_passes_after_placing_it() {
    let mut s = Session::new();
    bridge(&mut s);
    ok(
        &mut s,
        json!({"op":"place","object":"deck","on":["bank_l","bank_r"],"at":[0,0]}),
    );
    ok(
        &mut s,
        json!({"op":"place","object":"rail_right","on":"deck","at":[0,0.7]}),
    );
    // rail_left 4 cm above the deck.
    ok(
        &mut s,
        json!({"op":"transform","object":"rail_left","target":"object","translate":[0,-3.51,-0.7]}),
    );
    assert!((bbox(&s, "rail_left").0[1] - 1.24).abs() < 1e-5);
    // Without require: a report.
    let c = ok(&mut s, json!({"op":"check_contacts"}));
    let f = c["contacts"]["floating"].as_array().unwrap();
    assert_eq!(f.len(), 1, "{c}");
    assert_eq!(f[0]["object"], "rail_left");
    assert_eq!(f[0]["below"], "deck");
    assert!((f[0]["gap"].as_f64().unwrap() - 0.04).abs() < 1e-5, "{c}");
    // With require: fails, changing nothing, with a fix.
    let e = err(
        &mut s,
        json!({"op":"check_contacts","require":{"floating":0}}),
    );
    assert_eq!(e["code"], "check_failed", "{e}");
    let msg = e["message"].as_str().unwrap();
    assert!(
        msg.contains("rail_left floats 0.04 above deck: place it on deck"),
        "{msg}"
    );
    let fix = e["failures"][0]["fix"].clone();
    assert_eq!(
        fix,
        json!({"op":"place","object":"rail_left","on":"deck"}),
        "{e}"
    );
    assert!(e["hint"].as_str().unwrap().contains("fix"), "{e}");
    // Front ends add the first fix to the hint.
    struct Env;
    impl crate::command::hints::HintEnv for Env {
        fn ops_ref(&self, _: Option<&str>) -> String {
            "ops".into()
        }
        fn naming(&self) -> String {
            String::new()
        }
        fn empty_session(&self) -> String {
            String::new()
        }
        fn raise_limit(&self, _: u64, _: bool) -> String {
            String::new()
        }
    }
    let h = crate::command::hints::for_error(&e, None, &Env);
    assert!(h.contains("First fix") && h.contains("rail_left"), "{h}");
    // A batch ending in the check fails (the CLI then keeps the session).
    let out = run(
        &mut s,
        json!([{"op":"duplicate","object":"deck","name":"deck2"},{"op":"check_contacts","require":{"floating":0}}]),
    );
    assert_eq!(out["ok"], false);
    assert_eq!(out["failed_index"], 1, "{out}");
    ok(&mut s, json!({"op":"delete_object","object":"deck2"}));
    // The fix works.
    ok(&mut s, fix);
    ok(
        &mut s,
        json!({"op":"check_contacts","require":{"floating":0}}),
    );
}

#[test]
fn a_floating_group_is_caught_and_fixed_together() {
    let mut s = Session::new();
    bridge(&mut s);
    // The deck and rails stay together but float 0.5 above the banks.
    ok(
        &mut s,
        json!({"op":"place","object":"deck","on":["bank_l","bank_r"],"at":[0,0],"sink":-0.5}),
    );
    ok(
        &mut s,
        json!({"op":"place","object":"rail_left","on":"deck","at":[0,-0.7]}),
    );
    ok(
        &mut s,
        json!({"op":"place","object":"rail_right","on":"deck","at":[0,0.7]}),
    );
    let e = err(
        &mut s,
        json!({"op":"check_contacts","require":{"floating":0}}),
    );
    let f = e["failures"].as_array().unwrap();
    assert_eq!(f.len(), 3, "{e}");
    let deck = f.iter().find(|x| x["object"] == "deck").unwrap();
    assert_eq!(
        deck["fix"],
        json!({"op":"place","object":"deck","on":["bank_l","bank_r"],"with":["rail_left","rail_right"]}),
        "{e}"
    );
    let rail = f.iter().find(|x| x["object"] == "rail_left").unwrap();
    assert!(
        rail["detail"]
            .as_str()
            .unwrap()
            .contains("floats with deck"),
        "{e}"
    );
    ok(&mut s, deck["fix"].clone());
    ok(
        &mut s,
        json!({"op":"check_contacts","require":{"floating":0}}),
    );
    assert!((bbox(&s, "rail_left").0[1] - 1.2).abs() < 1e-6);
}

#[test]
fn intersecting_touching_and_gap_are_told_apart() {
    let mut s = Session::new();
    // a on b: touching.
    cube(&mut s, "a", [1.0, 1.0, 1.0], [0.0, 0.5, 0.0]);
    cube(&mut s, "b", [1.0, 1.0, 1.0], [0.2, 1.5, 0.0]);
    // c into d by 0.1: intersecting.
    cube(&mut s, "c", [1.0, 1.0, 1.0], [5.0, 0.5, 0.0]);
    cube(&mut s, "d", [1.0, 1.0, 1.0], [5.9, 0.5, 0.0]);
    // e and f 1 mm apart: within the 2 mm tolerance, contact.
    cube(&mut s, "e", [1.0, 1.0, 1.0], [10.0, 0.5, 0.0]);
    cube(&mut s, "f", [1.0, 1.0, 1.0], [11.001, 0.5, 0.0]);
    // g and h: boxes 1 mm apart along z, touching along x: their edges
    // are 1 mm apart, contact.
    cube(&mut s, "g", [1.0, 1.0, 1.0], [15.0, 0.5, 0.0]);
    cube(&mut s, "h", [1.0, 1.0, 1.0], [16.0, 0.5, 1.001]);
    // Two balls whose boxes overlap but whose surfaces do not: a gap.
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"s1","radius":0.5,"center":[30,0.5,0]}),
    );
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"s2","radius":0.5,"center":[30.8,0.5,0.8]}),
    );
    // i inside j: intersecting with no crossing surfaces.
    cube(&mut s, "j", [2.0, 2.0, 2.0], [20.0, 1.0, 0.0]);
    cube(&mut s, "i", [0.5, 0.5, 0.5], [20.0, 1.0, 0.0]);
    let c = ok(&mut s, json!({"op":"check_contacts","tolerance":0.002}));
    let pairs = c["contacts"]["pairs"].as_array().unwrap().clone();
    let kind = |a: &str, b: &str| -> (String, f64) {
        let p = pairs
            .iter()
            .find(|p| p["a"] == a && p["b"] == b)
            .unwrap_or_else(|| panic!("no pair {a} {b}: {pairs:?}"));
        (
            p["kind"].as_str().unwrap().to_string(),
            p["distance"].as_f64().unwrap(),
        )
    };
    assert_eq!(kind("a", "b").0, "contact");
    assert_eq!(kind("c", "d").0, "intersecting");
    let (k, d) = kind("e", "f");
    assert_eq!(k, "contact");
    assert!((d - 0.001).abs() < 1e-5, "{d}");
    assert_eq!(kind("j", "i").0, "intersecting");
    let (k, d) = kind("g", "h");
    assert_eq!(k, "contact", "{d}");
    let (k, d) = kind("s1", "s2");
    assert_eq!(k, "gap");
    let want = 0.8 * 2f64.sqrt() - 1.0;
    assert!((d - want).abs() < 0.03, "{d} vs {want}");
    // Moved 1 cm apart, g and h no longer pair up at a 2 mm tolerance.
    ok(
        &mut s,
        json!({"op":"transform","object":"h","target":"object","translate":[0,0,0.009]}),
    );
    let c = ok(&mut s, json!({"op":"check_contacts","objects":["g","h"]}));
    assert!(c["contacts"].get("pairs").is_none(), "{c}");
    let c = ok(
        &mut s,
        json!({"op":"check_contacts","objects":["g","h"],"tolerance":0.02}),
    );
    assert_eq!(c["contacts"]["pairs"][0]["kind"], "contact", "{c}");
    // require intersecting 0 fails on c/d and i/j.
    let e = err(
        &mut s,
        json!({"op":"check_contacts","require":{"intersecting":0}}),
    );
    assert_eq!(e["code"], "check_failed");
    assert_eq!(e["failures"].as_array().unwrap().len(), 2, "{e}");
    // b sits on a, so with y = 0 as ground nothing floats.
    let c = ok(
        &mut s,
        json!({"op":"check_contacts","require":{"floating":0}}),
    );
    assert_eq!(c["contacts"]["intersecting"], 2);
}

#[test]
fn place_errors_say_how_to_fix_them() {
    let mut s = Session::new();
    cube(&mut s, "box", [1.0, 1.0, 1.0], [0.0, 0.5, 0.0]);
    cube(&mut s, "cup", [0.2, 0.2, 0.2], [5.0, 3.0, 0.0]);
    let e = err(&mut s, json!({"op":"place","object":"cup","on":"box"}));
    assert_eq!(e["field"], "at", "{e}");
    assert!(e["hint"].as_str().unwrap().contains("\"at\""), "{e}");
    let e = err(&mut s, json!({"op":"place","object":"cup","on":"cup"}));
    assert_eq!(e["field"], "on");
    let e = err(&mut s, json!({"op":"place","object":"cup","on":"*"}));
    assert_eq!(e["field"], "on");
    let e = err(
        &mut s,
        json!({"op":"place","object":"cup","on":"box","direction":[0,0,0]}),
    );
    assert_eq!(e["field"], "direction");
    let e = err(
        &mut s,
        json!({"op":"place","object":"cup","on":"box","direction":[1,0,0],"at":[0,0]}),
    );
    assert_eq!(e["field"], "at");
    let e = err(
        &mut s,
        json!({"op":"place","object":"cup","on":"box","with":["box"]}),
    );
    assert_eq!(e["field"], "with");
    let e = err(&mut s, json!({"op":"place","object":"cup","on":"nope"}));
    assert_eq!(e["code"], "unknown_object");
    let e = err(&mut s, json!({"op":"check_contacts","tolerance":-1}));
    assert_eq!(e["field"], "tolerance");
    let e = err(
        &mut s,
        json!({"op":"check_contacts","require":{"floats":0}}),
    );
    assert_eq!(e["code"], "parse");
    // Sideways: against a wall along +x, with `with`.
    cube(&mut s, "wall", [0.2, 2.0, 2.0], [3.0, 1.0, 0.0]);
    cube(&mut s, "shelf", [0.4, 0.1, 0.5], [0.0, 1.0, 0.0]);
    cube(&mut s, "book", [0.1, 0.2, 0.1], [0.0, 1.15, 0.0]);
    let r = ok(
        &mut s,
        json!({"op":"place","object":"shelf","on":"wall","direction":[1,0,0],"with":["book"]}),
    );
    assert_eq!(r["changed_objects"], json!(["shelf", "book"]));
    assert!((bbox(&s, "shelf").1[0] - 2.9).abs() < 1e-5);
    assert!((bbox(&s, "book").0[0] - 2.65).abs() < 1e-5);
}

#[test]
fn review_cases_support_burial_open_containers_and_warnings() {
    let mut s = Session::new();
    // A ball on a box touches at one point: support 1, spread 0. It
    // counts by default and floats under require.min_support.
    cube(&mut s, "box", [1.0, 1.0, 1.0], [0.0, 0.5, 0.0]);
    ok(&mut s, json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","radius":0.2,"center":[0,3,0]}));
    ok(&mut s, json!({"op":"place","object":"ball","on":"box","contact":"first"}));
    cube(&mut s, "slab", [0.8, 0.1, 0.8], [3.0, 0.05, 0.0]);
    let c = ok(&mut s, json!({"op":"check_contacts","require":{"floating":0}}));
    let p = c["contacts"]["pairs"][0].clone();
    assert_eq!((p["a"].as_str(), p["kind"].as_str()), (Some("box"), Some("contact")), "{c}");
    assert_eq!(p["support"], 1, "{c}");
    assert_eq!(p["spread"], 0.0, "{c}");
    let e = err(
        &mut s,
        json!({"op":"check_contacts","require":{"floating":0,"min_support":0.05}}),
    );
    assert_eq!(e["failures"][0]["object"], "ball", "{e}");
    assert!(e["failures"][0]["detail"].as_str().unwrap().contains("only at a point"), "{e}");
    // A flat part on a box has a broad support.
    ok(&mut s, json!({"op":"place","object":"slab","on":"box","at":[0,0]}));
    ok(&mut s, json!({"op":"delete_object","object":"ball"}));
    let c = ok(
        &mut s,
        json!({"op":"check_contacts","require":{"floating":0,"min_support":0.05}}),
    );
    let p = c["contacts"]["pairs"][0].clone();
    assert!(p["support"].as_u64().unwrap() >= 4 && p["spread"].as_f64().unwrap() > 1.0, "{c}");
    // Buried wholly under y = 0 is not standing on the ground.
    cube(&mut s, "buried", [0.5, 0.5, 0.5], [9.0, -2.0, 0.0]);
    let c = ok(&mut s, json!({"op":"check_contacts"}));
    assert_eq!(c["contacts"]["floating"][0]["object"], "buried", "{c}");
    ok(&mut s, json!({"op":"delete_object","object":"buried"}));
    // An open shell around a part: a warning, not "inside".
    ok(&mut s, json!({"op":"create_primitive","kind":"cylinder","name":"tube","radius":1,"height":2,"capped":false,"center":[20,1,0]}));
    cube(&mut s, "core", [0.3, 0.3, 0.3], [20.0, 0.15, 0.0]);
    let c = ok(&mut s, json!({"op":"check_contacts","objects":["tube","core"]}));
    assert_eq!(c["contacts"]["gap"], 1, "{c}");
    assert!(c["warnings"][0].as_str().unwrap().contains("open"), "{c}");
    // place warns on a negative sink and on ground rising more than half
    // the part's height under it.
    let obj = "v -5 -1 -5\nv 5 1 -5\nv 5 1 5\nv -5 -1 5\nf 1 3 2\nf 1 4 3\n";
    ok(&mut s, json!({"op":"import_obj","name":"slope","data":base64::encode(obj.as_bytes())}));
    cube(&mut s, "plank", [2.0, 0.1, 0.4], [-30.0, 5.0, 0.0]);
    let r = ok(&mut s, json!({"op":"place","object":"plank","on":"slope","at":[0,0]}));
    assert!(r["warnings"][0].as_str().unwrap().contains("\"contact\":\"first\""), "{r}");
    let r = ok(&mut s, json!({"op":"place","object":"plank","on":"slope","contact":"first","sink":-0.1}));
    assert!(r["warnings"][0].as_str().unwrap().contains("negative"), "{r}");
}

/// The literal terrain the determinism batch imports (the same text is in
/// `web/test/wasm-session.test.mjs`).
pub(super) const HASH_TERRAIN_OBJ: &str = "v -2 0.1 -2\nv 0 0.4 -2\nv 2 0.2 -2\nv -2 0.3 0\nv 0 0.9 0\nv 2 0.5 0\nv -2 0 2\nv 0 0.6 2\nv 2 0.35 2\nf 1 5 2\nf 1 4 5\nf 2 6 3\nf 2 5 6\nf 4 8 5\nf 4 7 8\nf 5 9 6\nf 5 8 9\n";

/// The batch in `web/test/wasm-session.test.mjs` (`PLACE_HASH_BATCH`):
/// positions after place (full, first, align_normal) and align hash the
/// same natively and in wasm.
#[test]
fn place_positions_hash_is_pinned() {
    let mut s = Session::new();
    let batch = json!([
        {"op":"import_obj","name":"terrain","data":base64::encode(HASH_TERRAIN_OBJ.as_bytes())},
        {"op":"create_primitive","kind":"cube","name":"house","size":[1.2,0.8,1],"center":[0.3,3,-0.4]},
        {"op":"place","object":"house","on":"terrain","sink":0.03},
        {"op":"create_primitive","kind":"cube","name":"rock","size":0.3,"center":[0,3,0]},
        {"op":"place","object":"rock","on":"terrain","at":[-1.1,0.9],"align_normal":true,"contact":"first"},
        {"op":"create_primitive","kind":"cube","name":"lid","size":[1.3,0.1,1.1],"center":[2,2,2]},
        {"op":"align","object":"lid","to":"house","axis":"y","mode":"min","target_mode":"max"},
        {"op":"align","object":"lid","to":"house","axis":"x"},
        {"op":"align","object":"lid","to":"house","axis":"z"},
        {"op":"check_contacts","ground":"terrain","require":{"floating":0}}
    ]);
    let out: Value = serde_json::from_str(&s.apply_json(&batch.to_string())).unwrap();
    assert_eq!(out["ok"], true, "{out}");
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for name in ["house", "rock", "lid"] {
        let o = s.objects.iter().find(|o| o.name == name).unwrap();
        for v in o.mesh.vertices() {
            for x in o.mesh.position(v) {
                for b in x.to_bits().to_le_bytes() {
                    h ^= b as u64;
                    h = h.wrapping_mul(0x100_0000_01b3);
                }
            }
        }
    }
    if std::env::var_os("MESHFORGE_PRINT_HASHES").is_some() {
        println!("PLACE_POS_FNV {h:x}");
    }
    assert_eq!(format!("{h:x}"), PLACE_POS_FNV);
}

const PLACE_POS_FNV: &str = "52d7436a09536c12";

/// Failures are listed in full up to 100, then 100 of them, with their number
/// beside them.
#[test]
fn a_long_list_of_failures_is_cut() {
    for (cubes, floating) in [(14usize, 0usize), (15, 0), (14, 9), (14, 10), (2, 120)] {
        let mut s = Session::new();
        for i in 0..cubes {
            ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":format!("c{i}"),"center":[0.01 * i as f64, 0.5 + 0.02 * i as f64, 0.03 * i as f64]}));
        }
        for i in 0..floating {
            ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":format!("f{i}"),"center":[3.0 * (i + 1) as f64, 5, 0]}));
        }
        let pairs = cubes * (cubes - 1) / 2;
        let e = err(&mut s, json!({"op":"check_contacts","require":{"floating":0,"intersecting":0}}));
        let total = floating + pairs;
        let list = e["failures"].as_array().unwrap();
        assert_eq!(list.len(), total.min(100), "{cubes} {floating}");
        let mut want: Vec<(String, String)> = (0..floating).map(|i| (format!("f{i}"), "floating".into())).collect();
        for i in 0..cubes {
            for j in i + 1..cubes {
                want.push((format!("c{i} intersects c{j} "), "intersecting".into()));
            }
        }
        for (f, (name, problem)) in list.iter().zip(&want) {
            assert_eq!(f["problem"], *problem);
            assert!(f["detail"].as_str().unwrap().starts_with(name.as_str()), "{f}: {name}");
        }
        let hint = e["hint"].as_str().unwrap();
        let message = e["message"].as_str().unwrap();
        assert!(message.ends_with(&format!("; and {} more", total - 8)), "{message}");
        if total <= 100 {
            assert!(e.get("failures_total").is_none() && hint.starts_with("run each failure's fix"), "{e}");
        } else {
            assert_eq!(e["failures_total"], total);
            let first = if floating > 100 { ", any with a fix first" } else { "" };
            assert!(hint.starts_with(&format!("failures lists only 100 of {total}{first}; run")), "{hint}");
        }
    }
}

/// Floating objects are named in the order of the scene, however their groups
/// lie in each other; a list that is cut has the ones with a fix first, both
/// parts in that order.
#[test]
fn floating_objects_keep_their_order() {
    for (stacks, high) in [(7usize, 4usize), (30, 4)] {
        let mut s = Session::new();
        // Layer by layer from the top, so that every stack's base comes last.
        for i in 0..stacks * high {
            let (stack, up) = (i % stacks, high - 1 - i / stacks);
            ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":format!("p{i}"),"center":[3 * stack, 5 + up, 0]}));
        }
        let names = |v: &Value| -> Vec<String> {
            v.as_array().unwrap().iter().map(|f| f["object"].as_str().unwrap().into()).collect()
        };
        let n = stacks * high;
        let all: Vec<String> = (0..n).map(|i| format!("p{i}")).collect();
        let r = ok(&mut s, json!({"op":"check_contacts"}));
        assert_eq!(names(&r["contacts"]["floating"]), all);
        let e = err(&mut s, json!({"op":"check_contacts","require":{"floating":0}}));
        let mut want = all;
        if n > 100 {
            want.rotate_right(stacks);
            want.truncate(100);
        }
        assert_eq!(names(&e["failures"]), want);
    }
}

/// A floating stack made from the top down: only its base, the last part, has
/// a fix. A list that is cut names it first and goes on in order.
#[test]
fn a_cut_list_keeps_the_fix() {
    for parts in [100usize, 101, 150] {
        let mut s = Session::new();
        for i in 0..parts {
            ok(&mut s, json!({"op":"create_primitive","kind":"cube","name":format!("p{i}"),"center":[0, 1.5 + (parts - 1 - i) as f64, 0]}));
        }
        let e = err(&mut s, json!({"op":"check_contacts","require":{"floating":0}}));
        let list = e["failures"].as_array().unwrap();
        assert_eq!(list.len(), 100);
        let base = parts - 1;
        let mut want: Vec<usize> = (0..parts).collect();
        if parts > 100 {
            want.insert(0, base);
        }
        for (f, i) in list.iter().zip(want) {
            assert_eq!(f["object"], format!("p{i}"));
            assert_eq!(f.get("fix").is_some_and(|x| !x.is_null()), i == base, "{f}");
        }
        // The fix does what it says.
        let fix = list.iter().find_map(|f| f.get("fix").filter(|x| !x.is_null())).unwrap();
        for c in fix.as_array().cloned().unwrap_or_else(|| vec![fix.clone()]) {
            ok(&mut s, c);
        }
        ok(&mut s, json!({"op":"check_contacts","require":{"floating":0}}));
    }
}
