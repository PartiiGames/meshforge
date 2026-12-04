//! 3D text with arbitrary font bytes: `TtfFont::parse`, `text::predict_faces`
//! and `text::build_text` directly, and `load_font` + `create_text` through
//! the command API. Layout: 6 option bytes, a text length, the text, then
//! the font file (seeded with the generated TrueType fixtures).
//! Checks: every glyph mesh validates, is NaN-free and closed; the face
//! prediction the budget uses is an upper bound; the session stays within
//! its budget. Hostile outlines must end in an error, not a hang (run with
//! `-timeout`).
#![no_main]

mod common;

use common::{base64, check_mesh, check_session, is_closed, Bytes};
use libfuzzer_sys::fuzz_target;
use meshforge::command::{Session, SessionOptions};
use meshforge::text::{build_text, predict_faces, Align, Font, TextOptions, TtfFont, VAlign};
use serde_json::json;

const CHARS: &[char] = &[
    'O', 'H', 'I', 'A', 'g', '@', '%', '&', 'é', 'ß', '中', '😀', '\u{0}', '\u{FFFD}',
];

fuzz_target!(|data: &[u8]| {
    let mut b = Bytes::new(data);
    let flags = b.u8();
    let o = TextOptions {
        size: b.f32_in(0.0, 2.0),
        depth: b.f32_in(0.0, 0.5),
        align: [Align::Left, Align::Center, Align::Right][(flags & 3) as usize % 3],
        valign: [VAlign::Baseline, VAlign::Top, VAlign::Center][((flags >> 2) & 3) as usize % 3],
        letter_spacing: if flags & 16 != 0 {
            b.f32_in(-1.0, 1.0)
        } else {
            0.0
        },
        line_spacing: 1.0,
        per_glyph: flags & 32 != 0,
        bevel: if flags & 64 != 0 {
            b.f32_in(0.0, 0.1)
        } else {
            0.0
        },
        bevel_segments: 1 + b.u8() as u32 % 5,
        curve_segments: 1 + b.u8() as u32 % 24,
    };
    let n = b.u8() as usize % 24;
    let text: String = (0..n)
        .map(|_| {
            let c = b.u8();
            match c {
                0x20..=0x7e => c as char,
                0x80..=0x8f => '\n',
                0x90..=0x9f => ' ',
                _ => CHARS[c as usize % CHARS.len()],
            }
        })
        .collect();
    let font_bytes = b.rest();

    let font = match TtfFont::parse(font_bytes.to_vec()) {
        Ok(f) => {
            let _ = (
                f.family(),
                f.glyph_count(),
                f.units_per_em(),
                f.cap_height(),
            );
            Font::Ttf(f)
        }
        Err(_) => Font::Builtin,
    };
    // build_text leaves these checks to its callers; these are the command
    // layer's (text_cmd.rs). The command path below gets the raw values.
    let extent = |x: f32| (1e-4..=1e4).contains(&x);
    let valid = extent(o.size)
        && extent(o.depth)
        && (-1.0..=10.0).contains(&o.letter_spacing)
        && o.bevel.is_finite()
        && o.bevel >= 0.0;
    let pred = predict_faces(&text, &font, &o);
    if let Some(Ok(t)) = valid.then(|| build_text(&text, &font, &o)) {
        let mut faces = 0u64;
        for m in &t.meshes {
            check_mesh(m, &format!("text {text:?}"));
            assert!(is_closed(m), "text {text:?}: glyph mesh has boundary edges");
            faces += m.num_faces() as u64;
        }
        assert!(t.width.is_finite() && t.height.is_finite());
        if let Ok(p) = pred {
            assert!(
                faces <= p,
                "text {text:?}: built {faces} faces, predicted {p}"
            );
        }
    }

    // The same through the command API, with a small budget.
    if flags & 128 != 0 {
        let mut s = Session::with_options(SessionOptions {
            max_faces: 5000,
            max_total_faces: 5000,
            ..Default::default()
        });
        let lf = json!({"op":"load_font","name":"f","data":base64(font_bytes)});
        let loaded = s.apply_json(&lf.to_string()).contains("\"ok\":true");
        let mut c = json!({"op":"create_text","text":text,"size":o.size,"depth":o.depth,
            "per_glyph":o.per_glyph,"bevel":o.bevel,"bevel_segments":o.bevel_segments,
            "curve_segments":o.curve_segments,"letter_spacing":o.letter_spacing});
        if loaded {
            c["font"] = json!("f");
        }
        let _ = s.apply_json(&c.to_string());
        check_session(&s, "create_text");
    }
});
