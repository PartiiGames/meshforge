//! Regression tests for bugs the fuzz targets (`fuzz/`) found, each built
//! from the minimised input.

#[cfg(feature = "bevel")]
use meshforge::{EdgeId, Mesh, VertId};

#[cfg(feature = "bevel")]
fn edges(m: &Mesh, pairs: &[(u32, u32)]) -> Vec<EdgeId> {
    m.edges()
        .filter(|&e| {
            let (a, b) = m.edge_vertices(e);
            pairs.iter().any(|&(x, y)| {
                let (x, y) = (VertId::new(x), VertId::new(y));
                (a, b) == (x, y) || (a, b) == (y, x)
            })
        })
        .collect()
}

/// fuzz target `bevel_inset_extrude`: bevelling two opposite edges at the
/// apex of a steep cone opened a hole there (Euler characteristic 2 -> 1).
/// The bevelled edges are nearly parallel, so neither run of kept edges
/// between them got a meeting point, and both kept the apex in their chain.
#[cfg(feature = "bevel")]
#[test]
fn bevel_steep_cone_apex_stays_closed() {
    use meshforge::ops::{bevel_edges, BevelOptions};
    for (segs, pairs) in [
        (16u32, vec![(4u32, 16u32), (12, 16)]),
        (8, vec![(0, 8), (4, 8)]),
    ] {
        for segments in 1..=3 {
            let mut m = Mesh::cone(0.1, 2.0, segs, true);
            let sel = edges(&m, &pairs);
            assert_eq!(sel.len(), 2);
            let r = bevel_edges(
                &mut m,
                &sel,
                0.0375,
                segments,
                0.5,
                &BevelOptions::default(),
            )
            .unwrap();
            assert_eq!(r.bevelled_edges, 2);
            m.validate().unwrap();
            assert!(
                m.boundary_loops().is_empty(),
                "cone {segs}, {segments} segments: hole at the apex"
            );
            assert_eq!(m.euler_characteristic(), 2);
        }
    }
}

/// fuzz target `text`: `create_text` accepted any positive `size`, and a
/// subnormal one (1e-42) gave the object infinite UVs (UV = position /
/// size). Size and depth are now limited to 0.0001..=10000.
#[cfg(feature = "command")]
#[test]
fn create_text_rejects_extreme_size_and_depth() {
    use meshforge::attr::{AttrDomain, UV0};
    use meshforge::command::Session;
    for bad in [
        r#"{"op":"create_text","text":"O","size":1e-42}"#,
        r#"{"op":"create_text","text":"O","size":3e38}"#,
        r#"{"op":"create_text","text":"O","depth":1e-40}"#,
        r#"{"op":"create_text","text":"O","depth":2e29}"#,
    ] {
        let mut s = Session::new();
        let r: serde_json::Value = serde_json::from_str(&s.apply_json(bad)).unwrap();
        assert_eq!(r["ok"], false, "{bad}");
        assert_eq!(r["error"]["code"], "invalid_argument", "{bad}: {r}");
        assert!(
            !r["error"]["hint"].as_str().unwrap_or("").is_empty(),
            "{bad}: {r}"
        );
        assert!(s.objects().is_empty());
    }
    for good in [1e-4f32, 1.0, 1e4] {
        let mut s = Session::new();
        let r = s.apply_json(&format!(
            r#"{{"op":"create_text","text":"OH","size":{good},"depth":{good},"name":"t"}}"#
        ));
        assert!(r.contains(r#""ok":true"#), "{good}: {r}");
        let m = &s.object("t").unwrap().mesh;
        m.validate().unwrap();
        let uv = m.attr(AttrDomain::Corner, UV0).unwrap().as_vec2().unwrap();
        assert!(
            uv.iter().flatten().all(|x| x.is_finite()),
            "size {good}: non-finite UV"
        );
    }
}

/// fuzz target `bevel_inset_extrude`: widths near `f32::MAX` (1e37 and up)
/// overflowed to infinite or NaN positions and UVs, or an internal error.
/// Widths are now limited to 0..=1000000 (kernel, command and modifier).
#[cfg(all(feature = "command", feature = "bevel"))]
#[test]
fn bevel_rejects_overflowing_width() {
    use meshforge::command::Session;
    use meshforge::ops::{bevel_edges, BevelError, BevelOptions, WidthMode, MAX_BEVEL_WIDTH};
    let o = BevelOptions {
        width_mode: WidthMode::Depth,
        clamp_overlap: false,
        harden_normals: true,
    };
    let mut m = Mesh::cube(1.0);
    let sel: Vec<EdgeId> = m.edges().step_by(2).collect();
    assert_eq!(
        bevel_edges(&mut m, &sel, 1e37, 6, 0.3125, &o),
        Err(BevelError::BadWidth(1e37))
    );
    let r = bevel_edges(&mut m, &sel, MAX_BEVEL_WIDTH, 6, 0.3125, &o).unwrap();
    assert!(r.bevelled_edges > 0);
    m.validate().unwrap();
    for cmd in [
        r#"{"op":"bevel","object":"b","select":{"all":true},"width":1e37}"#,
        r#"{"op":"add_modifier","object":"b","modifier":{"type":"bevel","width":1e37}}"#,
    ] {
        let mut s = Session::new();
        s.apply_json(r#"{"op":"create_primitive","kind":"cube","name":"b"}"#);
        let r: serde_json::Value = serde_json::from_str(&s.apply_json(cmd)).unwrap();
        assert_eq!(r["ok"], false, "{cmd}: {r}");
        assert!(
            r["error"]["field"]
                .as_str()
                .unwrap_or("")
                .ends_with("width"),
            "{cmd}: {r}"
        );
    }
}

/// fuzz target `text` (minimised input, 18 bytes; the font is its last
/// 12): a font collection header claiming 0x78fe7278 faces made ttf-parser
/// 0.25.1 size its offset table first and trip a debug assertion
/// (parser.rs:770). `TtfFont::parse` now refuses such headers first. This
/// workspace turns ttf-parser's debug assertions off in `dev`
/// (`[profile.dev.package.ttf-parser]`), so here the test checks the error;
/// crates that depend on meshforge get the assertions live in their debug
/// builds, and so does `fuzz/` (`cargo fuzz run -a text <this input>`).
#[cfg(feature = "ttf")]
#[test]
fn ttf_collection_header_too_short_is_an_error() {
    use meshforge::text::TtfFont;
    let input: &[u8] = b"\x0e\x00\x00\x00\x0e\x78ttcfszxrx\xferx";
    assert_eq!(input.len(), 18);
    for font in [
        &input[6..],
        b"ttcf",
        b"ttcf\x00\x01\x00\x00",
        b"ttcf\x00\x01\x00\x00\x00\x00\x00\x00",
    ] {
        assert!(TtfFont::parse(font.to_vec()).is_err(), "{font:?}");
    }
    #[cfg(feature = "command")]
    {
        let mut s = meshforge::command::Session::new();
        let data: String = {
            // base64 of the 12 font bytes
            const A: &[u8; 64] =
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            input[6..]
                .chunks(3)
                .flat_map(|c| {
                    let n = (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32;
                    (0..4).map(move |i| A[(n >> (18 - 6 * i)) as usize & 63] as char)
                })
                .collect()
        };
        let r = s.apply_json(&format!(
            r#"{{"op":"load_font","name":"f","data":"{data}"}}"#
        ));
        assert!(r.contains(r#""ok":false"#), "{r}");
    }
}

/// fuzz target `text` (586-byte input; this file is its font, a damaged
/// copy of the generated test font): a `cmap` format-12 subtable claiming a
/// huge group count tripped the same ttf-parser debug assertion during
/// glyph lookup (`Subtable12::parse`, format12.rs:43). `TtfFont::parse`
/// now checks the 32-bit counts of cmap formats 10, 12, 13 and 14.
#[cfg(feature = "ttf")]
#[test]
fn ttf_cmap_count_past_the_table_is_an_error() {
    use meshforge::text::{FontError, TtfFont};
    let font = include_bytes!("fuzz-inputs/ttf-cmap12-count.ttf");
    match TtfFont::parse(font.to_vec()) {
        Err(FontError::NotAFont(m)) => assert!(m.contains("cmap"), "{m}"),
        other => panic!("expected a damaged-cmap error, got {other:?}"),
    }
    // The undamaged generated font still loads.
    TtfFont::parse(meshforge::text::fixture::font()).unwrap();
}
