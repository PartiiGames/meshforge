//! Texture groom maps through the command API: `texture` masks,
//! `density_texture`, `length_texture` (fur on a sphere: no characters).

use super::*;
use crate::strands::{Channel, Curves, RootTexture};
use serde_json::Value;
use std::sync::Arc;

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

/// An 8-bit PNG of `channels` (1 grey, 3 RGB) samples per texel, rows from
/// the top, filter 0.
pub(super) fn png(w: u32, h: u32, channels: u8, texels: &[u8]) -> Vec<u8> {
    assert_eq!(texels.len(), (w * h) as usize * channels as usize);
    fn crc(d: &[u8]) -> u32 {
        let mut c = 0xFFFF_FFFFu32;
        for &b in d {
            c ^= b as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
        !c
    }
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut chunk = |k: &[u8; 4], body: &[u8]| {
        out.extend((body.len() as u32).to_be_bytes());
        let mut t = k.to_vec();
        t.extend_from_slice(body);
        out.extend_from_slice(&t);
        out.extend(crc(&t).to_be_bytes());
    };
    let mut ihdr = w.to_be_bytes().to_vec();
    ihdr.extend(h.to_be_bytes());
    ihdr.extend([8, if channels == 1 { 0 } else { 2 }, 0, 0, 0]);
    chunk(b"IHDR", &ihdr);
    let stride = (w * channels as u32) as usize;
    let mut raw = Vec::new();
    for row in texels.chunks(stride) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    chunk(b"IDAT", &miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6));
    chunk(b"IEND", &[]);
    out
}

/// A ball with a "stripes" map: 4 x 1 grey texels black, black, white,
/// white (u in 0.125..0.375 reads 0, 0.625..0.875 reads 1).
fn ball() -> Session {
    let mut s = Session::new();
    ok(
        &mut s,
        json!({"op":"create_primitive","kind":"uv_sphere","name":"ball","radius":0.5,"segments":32,"rings":16}),
    );
    let img = png(4, 1, 1, &[0, 0, 255, 255]);
    ok(&mut s, json!({"op":"load_image","name":"stripes","data":base64::encode(&img)}));
    s
}

fn curves(s: &Session, n: &str) -> Curves {
    s.object(n).unwrap().hair.as_ref().unwrap().curves.clone()
}

/// The stripes map on the ball, as the command builds it.
fn stripes(s: &Session) -> RootTexture {
    let bytes = s.images.iter().find(|i| i.name == "stripes").unwrap().image.data.clone().unwrap();
    let img = crate::io::png::decode(&bytes).unwrap();
    RootTexture::new(&s.object("ball").unwrap().mesh, "uv0", Arc::new(img), Channel::Luma, false).unwrap()
}

#[test]
fn density_texture_keeps_roots_by_the_map() {
    let mut s = ball();
    let r = ok(
        &mut s,
        json!({"op":"hair_generate","object":"ball","name":"h","count":4000,"seed":2,"density_texture":{"image":"stripes"}}),
    );
    let n = r["hair"]["strands"].as_u64().unwrap();
    // The map's mean over the ball is 0.5 (half the u range black, half
    // white, linear between): about 2000 kept.
    assert!((1700..2300).contains(&n), "{n} strands kept of 4000");
    let t = stripes(&s);
    let c = curves(&s, "h");
    let v = t.values(&c.roots);
    assert!(v.iter().all(|&x| x > 0.0), "a root where the map is 0 was kept");
    assert!(v.iter().filter(|&&x| x >= 0.999).count() > 600, "white band keeps its roots");
    // Inverted: the other half.
    let r = ok(
        &mut s,
        json!({"op":"hair_generate","object":"ball","name":"inv","count":4000,"seed":2,"density_texture":{"image":"stripes","invert":true}}),
    );
    let m = r["hair"]["strands"].as_u64().unwrap();
    assert!((1700..2300).contains(&m), "{m}");
    assert!(t.values(&curves(&s, "inv").roots).iter().all(|&x| x < 1.0));
    // Interpolated children take the same map.
    let r = ok(
        &mut s,
        json!({"op":"hair_interpolate","object":"h","name":"kids","count":3000,"density_texture":{"image":"stripes","channel":"r"}}),
    );
    assert!(r["hair"]["strands"].as_u64().unwrap() < 2400);
    assert!(t.values(&curves(&s, "kids").roots).iter().all(|&x| x > 0.0));
    // Deterministic.
    let again = {
        let mut s2 = ball();
        ok(
            &mut s2,
            json!({"op":"hair_generate","object":"ball","name":"h","count":4000,"seed":2,"density_texture":{"image":"stripes"}}),
        );
        curves(&s2, "h")
    };
    assert_eq!(again, c);
}

#[test]
fn length_texture_scales_lengths() {
    let mut s = ball();
    ok(
        &mut s,
        json!({"op":"hair_generate","object":"ball","name":"h","count":800,"length":0.2,"points":4,"length_texture":{"image":"stripes"}}),
    );
    let c = curves(&s, "h");
    let t = stripes(&s);
    for (i, r) in c.roots.iter().enumerate() {
        let want = 0.2 * t.value(r).max(1e-3);
        let got = c.strand_length(i);
        assert!((got - want).abs() < 1e-4 + 1e-3 * want, "strand {i}: {got} vs {want}");
    }
}

#[test]
fn texture_masks_grooming_and_brushes() {
    let mut s = ball();
    ok(&mut s, json!({"op":"hair_generate","object":"ball","name":"h","count":1500,"length":0.1,"points":6,"seed":1}));
    let before = curves(&s, "h");
    let t = stripes(&s);
    let v = t.values(&before.roots);
    ok(&mut s, json!({"op":"hair_trim","object":"h","factor":0.5,"texture":{"image":"stripes"}}));
    let after = curves(&s, "h");
    for i in 0..after.len() {
        let (l0, l1) = (before.strand_length(i), after.strand_length(i));
        if v[i] == 0.0 {
            assert!((l1 - l0).abs() < 1e-6, "strand {i} under black changed");
        }
        if v[i] >= 0.999 {
            assert!((l1 - 0.5 * l0).abs() < 1e-4, "strand {i} under white not halved: {l0} -> {l1}");
        }
    }
    // A mask that keeps nothing in the stroke's reach adds nothing there;
    // add grows new strands only where the map is above 0.
    ok(&mut s, json!({"op":"undo"}));
    let n0 = curves(&s, "h").len();
    let r = ok(
        &mut s,
        json!({"op":"hair_stroke","object":"h","brush":"add","points":[[0,0,0.5],[0.5,0,0],[0,0,-0.5],[-0.5,0,0]],"radius":0.3,"count":400,"seed":3,"texture":{"image":"stripes"}}),
    );
    let c = curves(&s, "h");
    let added = r["stroke"]["added"].as_u64().unwrap() as usize;
    assert!(added > 0 && added < 400, "added {added}");
    assert_eq!(c.len(), n0 + added);
    let vals = t.values(&c.roots);
    assert!(vals[n0..].iter().all(|&x| x > 0.0), "a new strand grew where the map is 0");
    // select takes no strand mask.
    let e = err(
        &mut s,
        json!({"op":"hair_stroke","object":"h","brush":"select","paint_group":"g","points":[[0,0,0.5]],"radius":0.1,"texture":{"image":"stripes"}}),
    );
    assert_eq!(e["field"], "texture");
}

#[test]
fn texture_errors_name_the_field() {
    let mut s = ball();
    ok(&mut s, json!({"op":"hair_generate","object":"ball","name":"h","count":10}));
    ok(&mut s, json!({"op":"load_image","name":"sky","uri":"textures/sky.png"}));
    let e = err(&mut s, json!({"op":"hair_trim","object":"h","factor":0.5,"texture":{"image":"nope"}}));
    assert_eq!(e["field"], "texture.image");
    assert!(e["valid_range"].as_str().unwrap().contains("stripes"), "{e}");
    let e = err(&mut s, json!({"op":"hair_trim","object":"h","factor":0.5,"texture":{"image":"sky"}}));
    assert_eq!(e["field"], "texture.image");
    let e = err(&mut s, json!({"op":"hair_trim","object":"h","factor":0.5,"texture":{"image":"stripes","uv":3}}));
    assert_eq!(e["field"], "texture.uv");
    let e = err(&mut s, json!({"op":"hair_trim","object":"h","factor":0.5,"texture":{"image":"stripes","uv":9}}));
    assert_eq!(e["field"], "texture.uv");
    let e = err(&mut s, json!({"op":"hair_trim","object":"h","factor":0.5,"texture":{}}));
    assert_eq!(e["field"], "texture.image");
    let e = err(&mut s, json!({"op":"hair_generate","object":"ball","count":10,"length_texture":{"image":"nope"}}));
    assert_eq!(e["field"], "length_texture.image");
    let e = err(&mut s, json!({"op":"hair_generate","object":"ball","count":10,"density_texture":{"image":"stripes","channel":"x"}}));
    assert_eq!(e["code"], "parse");
    let e = err(&mut s, json!({"op":"hair_generate","object":"ball","count":10,"density_texture":{"image":"stripes","scale":2}}));
    assert_eq!(e["code"], "parse");
    // A corrupt PNG (valid header, broken data) is refused when used.
    let mut bad = png(4, 1, 1, &[0, 0, 255, 255]);
    let n = bad.len();
    bad[n - 20] ^= 0xFF;
    ok(&mut s, json!({"op":"load_image","name":"bad","data":base64::encode(&bad)}));
    let e = err(&mut s, json!({"op":"hair_trim","object":"h","factor":0.5,"texture":{"image":"bad"}}));
    assert_eq!(e["field"], "texture.image");
}

#[cfg(feature = "rayon")]
#[test]
fn texture_maps_are_thread_count_independent() {
    fn run_all() -> Vec<Curves> {
        let mut s = ball();
        let mut out = Vec::new();
        for cmd in [
            json!({"op":"hair_generate","object":"ball","name":"g","count":3000,"seed":4,"density_texture":{"image":"stripes"},"length_texture":{"image":"stripes","invert":true}}),
            json!({"op":"hair_interpolate","object":"g","name":"c","count":20000,"seed":4,"density_texture":{"image":"stripes"}}),
            json!({"op":"hair_frizz","object":"c","distance":0.004,"seed":3,"texture":{"image":"stripes"}}),
            json!({"op":"hair_stroke","object":"c","brush":"density","points":[[0,0.5,0]],"radius":0.3,"density":3000,"seed":7,"texture":{"image":"stripes"}}),
        ] {
            let name = if cmd["op"] == "hair_generate" { "g" } else { "c" };
            ok(&mut s, cmd);
            out.push(curves(&s, name));
        }
        out
    }
    let pool = |n| rayon::ThreadPoolBuilder::new().num_threads(n).build().unwrap();
    let one = pool(1).install(run_all);
    for n in [2usize, 4, 8] {
        let many = pool(n).install(run_all);
        for (k, (a, b)) in one.iter().zip(&many).enumerate() {
            assert_eq!(a, b, "step {k}: {n} threads changed the strands");
        }
    }
}
