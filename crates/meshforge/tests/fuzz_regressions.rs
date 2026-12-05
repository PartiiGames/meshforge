//! Regression tests for bugs the fuzz targets (`fuzz/`) found, each built
//! from the minimised input.

#[cfg(feature = "bevel")]
use meshforge::EdgeId;
#[cfg(any(feature = "bevel", feature = "decimate"))]
use meshforge::{Mesh, VertId};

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
/// Review of the apex fix: a bevel straight through a vertex (nearly
/// anti-parallel bevelled edges with long runs of kept edges on both
/// sides) takes the same no-meeting-point path. A full meridian loop on a
/// UV sphere must stay closed, with the vertex counts of ece2507 (before
/// the fix and before per-cluster clamping). On a148581 without the fix,
/// rings 64 and 200 opened a hole at each pole (Euler 0).
#[cfg(feature = "bevel")]
#[test]
fn bevel_meridian_loop_through_sphere_poles_stays_closed() {
    use meshforge::ops::{bevel_edges, BevelOptions};
    for (rings, segments, vertices) in [
        (8u32, 1u32, 130usize),
        (8, 3, 162),
        (64, 1, 1138),
        (64, 2, 1266),
        (200, 1, 3586),
    ] {
        let mut m = Mesh::uv_sphere(1.0, 16, rings);
        let on = |p: [f32; 3]| p[0].abs() < 1e-4;
        let sel: Vec<EdgeId> = m
            .edges()
            .filter(|&e| {
                let (a, b) = m.edge_vertices(e);
                on(m.position(a)) && on(m.position(b))
            })
            .collect();
        assert_eq!(
            sel.len(),
            2 * rings as usize,
            "rings {rings}: the meridian loop"
        );
        let r = bevel_edges(&mut m, &sel, 0.01, segments, 0.5, &BevelOptions::default()).unwrap();
        assert_eq!(r.bevelled_edges, sel.len());
        m.validate().unwrap();
        assert!(
            m.boundary_loops().is_empty(),
            "rings {rings}, {segments} segments: hole"
        );
        assert_eq!(
            m.euler_characteristic(),
            2,
            "rings {rings}, {segments} segments"
        );
        assert_eq!(
            m.num_vertices(),
            vertices,
            "rings {rings}, {segments} segments: vertex count vs ece2507"
        );
    }
}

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
        let hint = r["error"]["hint"].as_str().unwrap_or("");
        assert!(hint.contains("scene units"), "{cmd}: no hint: {r}");
    }
}

/// fuzz target `command_batch` (soak at d07719c, 2 crashes): a grid of
/// `size_y` 2.9e38 overflowed to infinite positions and panicked in
/// `Mesh::grid` ("valid grid: NonFinitePosition"); one of `size_y` 1e22,
/// rotated and displaced, came back with every position NaN. Lengths,
/// offsets, scales and positions are now limited to ±1e9
/// (`MAX_COORDINATE`), and a command whose result would put a coordinate
/// outside that (or make it NaN) fails with field `result` and changes
/// nothing.
#[cfg(feature = "command")]
#[test]
fn commands_keep_coordinates_finite_and_within_1e9() {
    use meshforge::command::Session;
    let err = |s: &mut Session, cmd: &str| -> serde_json::Value {
        let r: serde_json::Value = serde_json::from_str(&s.apply_json(cmd)).unwrap();
        assert_eq!(r["ok"], false, "{cmd}: {r}");
        assert_eq!(r["error"]["code"], "invalid_argument", "{cmd}: {r}");
        assert!(
            !r["error"]["hint"].as_str().unwrap_or("").is_empty(),
            "{cmd}: no hint: {r}"
        );
        r["error"].clone()
    };
    // The two minimised inputs.
    let mut s = Session::new();
    let e = err(
        &mut s,
        r#"[{"kind":"grid","ny":8,"op":"create_primitive","size_y":288888888888888888888888888888888888885}]"#,
    );
    assert_eq!(e["field"], "size_y", "{e}");
    assert!(s.objects().is_empty());
    let e = err(
        &mut s,
        r#"[{"kind":"grid","name":"hill","nx":8,"ny":8,"op":"create_primitive","size_x":20,"size_y":10444444444444444444444},{"object":"hill","op":"transform","rotate_deg":[-67,0,5],"target":"object"},{"noise":{"amplitude":4,"frequency":5.2,"seed":2},"object":"hill","op":"displace"}]"#,
    );
    assert_eq!(e["field"], "size_y", "{e}");
    assert!(s.objects().is_empty());
    // Each kind of argument names itself.
    for (cmd, field) in [
        (
            r#"{"op":"create_primitive","kind":"uv_sphere","name":"a","radius":2e9}"#,
            "radius",
        ),
        (
            r#"{"op":"create_primitive","kind":"cube","name":"a","center":[0,3e38,0]}"#,
            "center",
        ),
        (
            r#"{"op":"create_primitive","kind":"cube","name":"a","size":[1,1,1e20]}"#,
            "size",
        ),
    ] {
        assert_eq!(err(&mut s, cmd)["field"], field, "{cmd}");
    }
    s.apply_json(r#"{"op":"create_primitive","kind":"cube","name":"box","size":1000}"#);
    for (cmd, field) in [
        (
            r#"{"op":"extrude","object":"box","faces":[3],"distance":2e9}"#,
            "distance",
        ),
        (
            r#"{"op":"transform","object":"box","target":"object","translate":[2e9,0,0]}"#,
            "translate",
        ),
        (
            r#"{"op":"displace","object":"box","noise":{"amplitude":1e30}}"#,
            "noise.amplitude",
        ),
        (
            r#"{"op":"displace","object":"box","noise":{"frequency":1e30}}"#,
            "noise.frequency",
        ),
    ] {
        assert_eq!(err(&mut s, cmd)["field"], field, "{cmd}");
    }
    // Results: a scale of 1e5 twice (1000 x 1e10), an array 1e9 apart.
    let r = s.apply_json(r#"{"op":"transform","object":"box","target":"object","scale":1e5}"#);
    assert!(r.contains(r#""ok":true"#), "{r}");
    let before = s.object("box").unwrap().mesh.clone();
    let undo = s.history().undo;
    for cmd in [
        r#"{"op":"transform","object":"box","target":"object","scale":1e5}"#,
        r#"{"op":"array","object":"box","count":3,"offset":[1e9,0,0]}"#,
        r#"{"op":"add_modifier","object":"box","modifier":{"type":"array","count":3,"offset":[1e9,0,0]}}"#,
    ] {
        let e = err(&mut s, cmd);
        assert_eq!(e["field"], "result", "{cmd}: {e}");
        assert!(
            s.object("box").unwrap().mesh == before,
            "{cmd} changed the mesh"
        );
        assert!(s.object("box").unwrap().modifiers.is_empty(), "{cmd}");
        assert_eq!(s.history().undo, undo, "{cmd} was recorded");
    }
}

/// A command that fails the coordinate check (field `result`) is like any
/// failed command: the redo stack survives it, and in a batch the commands
/// before it stay applied (`failed_index`, `"rolled_back": false`).
#[cfg(feature = "command")]
#[test]
fn coordinate_result_failure_keeps_redo_and_earlier_batch_commands() {
    use meshforge::command::Session;
    let json = |s: &mut Session, cmd: &str| -> serde_json::Value {
        serde_json::from_str(&s.apply_json(cmd)).unwrap()
    };
    let too_big = r#"{"op":"transform","object":"box","target":"object","scale":1e9}"#;
    let mut s = Session::new();
    json(
        &mut s,
        r#"{"op":"create_primitive","kind":"cube","name":"box","size":1000}"#,
    );
    let r = json(
        &mut s,
        r#"{"op":"transform","object":"box","target":"object","translate":[0,5,0]}"#,
    );
    assert_eq!(r["ok"], true, "{r}");
    let moved = s.object("box").unwrap().mesh.clone();
    assert_eq!(json(&mut s, r#"{"op":"undo"}"#)["ok"], true);
    let (undo, redo) = (s.history().undo, s.history().redo);
    assert_eq!(redo, 1);
    let r = json(&mut s, too_big);
    assert_eq!(r["error"]["field"], "result", "{r}");
    assert_eq!((s.history().undo, s.history().redo), (undo, redo));
    assert_eq!(json(&mut s, r#"{"op":"redo"}"#)["ok"], true);
    assert!(
        s.object("box").unwrap().mesh == moved,
        "redo after the failure"
    );

    // Mid-batch: the first two commands stay, the third fails on `result`.
    let mut s = Session::new();
    let r = json(
        &mut s,
        &format!(
            r#"[{{"op":"create_primitive","kind":"cube","name":"box","size":1000}},{{"op":"transform","object":"box","target":"object","translate":[0,5,0]}},{too_big}]"#
        ),
    );
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["failed_index"], 2, "{r}");
    assert_eq!(r["error"]["field"], "result", "{r}");
    assert!(
        s.object("box").unwrap().mesh == moved,
        "earlier commands kept"
    );

    // Angles get their own hint.
    let r = json(
        &mut s,
        r#"{"op":"transform","object":"box","target":"object","rotate_deg":[0,2e9,0]}"#,
    );
    assert_eq!(r["error"]["field"], "rotate_deg", "{r}");
    assert!(
        r["error"]["hint"].as_str().unwrap().contains("degrees"),
        "{r}"
    );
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

/// Decimates `faces` over `pos` (built like the `decimate` fuzz target's
/// polygon soups) and checks the target's invariants: valid, closed stays
/// closed, the shell count is kept (closed or `keep_shells`), finite error.
#[cfg(feature = "decimate")]
fn decimate_soup(
    pos: &[[f32; 3]],
    faces: &[&[u32]],
    target: meshforge::ops::DecimateTarget,
    opts: &meshforge::ops::DecimateOptions,
) -> Mesh {
    use meshforge::ops::decimate;
    let faces: Vec<Vec<u32>> = faces.iter().map(|f| f.to_vec()).collect();
    let mut m = Mesh::from_polygons(pos, &faces).unwrap();
    m.validate().unwrap();
    let closed = |m: &Mesh| m.edges().all(|e| !m.is_boundary_edge(e));
    let (was_closed, shells) = (closed(&m), m.shells().len());
    let r = decimate(&mut m, target, opts).unwrap();
    m.validate().unwrap();
    assert!(
        r.max_error.is_finite() && r.max_error >= 0.0,
        "max_error {}",
        r.max_error
    );
    if was_closed {
        assert!(closed(&m), "closed input got boundary edges");
    }
    if was_closed || opts.keep_shells {
        assert_eq!(m.shells().len(), shells, "shell count changed");
    }
    m
}

/// fuzz target `decimate`, "closed input got boundary edges" (65 crashes)
/// and "a shell vanished" (65; the count went up): a polygon with corners
/// at the same position was triangulated along a diagonal that is already
/// an edge of the mesh, so that edge had three or four triangles and the
/// rebuild cut the mesh there, before any collapse. Such polygons are now
/// split another way (a fan from another corner).
#[cfg(feature = "decimate")]
#[test]
fn decimate_polygon_diagonal_on_an_existing_edge() {
    use meshforge::ops::{DecimateOptions, DecimateTarget};
    // A closed tetrahedron-like mesh whose quad has its two halves' shared
    // diagonal 2-1 on an edge of both triangles (minimised input 019f40...).
    let m = decimate_soup(
        &[
            [-1.0, -1.0, -1.0],
            [-1.0, -1.0, -1.0],
            [-0.875, -0.25, -1.0],
            [-1.0, -1.0, 0.875],
        ],
        &[&[1, 2, 3], &[3, 2, 0, 1], &[1, 0, 2]],
        DecimateTarget::Ratio(0.5),
        &DecimateOptions {
            boundary_weight: 0.0,
            ..Default::default()
        },
    );
    assert_eq!(m.num_faces(), 4);
    // An open pentagon sharing two edges with a triangle (03fe99...),
    // with `keep_shells`.
    let p = [
        [-0.5, -1.0, -1.0],
        [-0.875, -1.0, -1.0],
        [-1.0, -1.0, -1.0],
        [-0.5, -1.0, -1.0],
        [-0.875, -1.0, -1.0],
    ];
    let keep = DecimateOptions {
        boundary_weight: 0.0,
        keep_shells: true,
        ..Default::default()
    };
    decimate_soup(
        &p,
        &[&[0, 2, 1], &[0, 1, 2, 3, 4]],
        DecimateTarget::Triangles(5),
        &keep,
    );
    // The same shape with locks, a 0° feature angle and an error target
    // (08b605...).
    let p = [
        [-1.0, 0.0, 0.0],
        [0.75, 0.375, -0.625],
        [-1.0, -1.0, -1.0],
        [0.75, 0.375, -0.625],
        [-1.0, 0.0, 0.0],
    ];
    decimate_soup(
        &p,
        &[&[2, 0, 1], &[1, 0, 2, 3, 4]],
        DecimateTarget::Error(0.0),
        &DecimateOptions {
            feature_angle_deg: Some(0.0),
            locked_vertices: vec![VertId::new(0), VertId::new(4)],
            ..keep
        },
    );
}

/// fuzz target `decimate`, "max_error inf" (21 crashes): three copies of
/// an open triangle eroded away next to a closed shell made of zero-area
/// triangles (two corners at the same position). The distance from the
/// vanishing points to those triangles was 0/0 (the closest-point test's
/// edge region of a zero-length edge), so no anchor was found and the
/// vanish cost was infinite (minimised input 062d5c...). Zero-length edges
/// now fall through to the other regions, and a zero-area triangle in the
/// decimate guard is measured by its edges.
#[cfg(feature = "decimate")]
#[test]
fn decimate_erosion_next_to_zero_area_shell_has_finite_error() {
    use meshforge::ops::{DecimateOptions, DecimateTarget};
    let (a, b, c) = ([-1.0, -1.0, -1.0], [-0.875, -1.0, -1.0], [-1.0, 1.0, -1.0]);
    let m = decimate_soup(
        &[a, a, b, c, [0.625, -0.5, -1.0], a, a, a, b, b, b, c, c],
        &[
            &[1, 0, 2],
            &[5, 3, 8],
            &[0, 1, 2],
            &[6, 11, 9],
            &[12, 10, 7],
        ],
        DecimateTarget::Ratio(1.64e-43),
        &DecimateOptions {
            boundary_weight: 0.0,
            ..Default::default()
        },
    );
    assert_eq!(
        m.num_faces(),
        2,
        "the open copies erode, the closed pair stays"
    );
}

/// fuzz target `command_batch` (2 crashes): `auto_weights` on a mesh more
/// than about 1.8e19 from its bones (a cylinder 2.1e36 tall; one centred
/// at z = 4.4e30) tripped the debug assertion "N rows left empty" in the
/// reach cap: squared distances overflowed `f32`, so no vertex (not even
/// those of the shells attached without the visibility test) got heat,
/// and in release the rows were filled from joint 0 whether it deforms or
/// not. Coordinates beyond `MAX_COORDINATE` (1e9) are now an error.
#[cfg(all(feature = "weights", feature = "command"))]
#[test]
fn auto_weights_rejects_coordinates_too_far_out() {
    use meshforge::command::Session;
    use meshforge::weights::{auto_weights_with, AutoWeightsOptions, TriMeshRef, WeightsError};
    use meshforge::Skeleton;
    let rig = |far: &str| {
        format!(
            r#"{{"op":"auto_weights","objects":["pole"],"skeleton":"pole_rig","joints":[{{"head":[2,0,0],"name":"base"}},{{"head":[2,1,0],"name":"top","parent":"base","tail":[8,{far},0]}}]}}"#
        )
    };
    let pole = |args: &str| {
        format!(
            r#"[{{"op":"create_primitive","kind":"cylinder","name":"pole",{args}}},{{"op":"loop_cut","object":"pole","cuts":5,"select":{{"edges":"vertical"}}}}]"#
        )
    };
    // The two fuzz inputs: since the command coordinate limit (±1e9) the
    // mesh itself is refused.
    for (args, field) in [
        (
            r#""center":[4,1,0],"height":2111111111111111111111111111111111111,"radius":0.05,"segments":3"#,
            "height",
        ),
        (
            r#""center":[1,1,4444444444444444444444444444440],"height":1,"radius":905.05,"segments":43"#,
            "center",
        ),
    ] {
        let mut s = Session::new();
        let r: serde_json::Value = serde_json::from_str(&s.apply_json(&pole(args))).unwrap();
        assert_eq!(r["ok"], false, "{r}");
        assert_eq!(r["error"]["field"], field, "{r}");
    }
    // A pole 1e9 tall binds; a joint beyond 1e9 is refused by auto_weights.
    for (far, ok) in [("2", true), ("2e9", false)] {
        let mut s = Session::new();
        let r = s.apply_json(&pole(
            r#""center":[4,1,0],"height":1e9,"radius":0.05,"segments":3"#,
        ));
        assert!(r.contains(r#""ok":true"#), "{r}");
        let r: serde_json::Value = serde_json::from_str(&s.apply_json(&rig(far))).unwrap();
        assert_eq!(r["ok"], ok, "{far}: {r}");
        if !ok {
            assert_eq!(r["error"]["code"], "invalid_argument", "{r}");
            assert_eq!(r["error"]["field"], "positions", "{r}");
        }
    }
    let pos = [[0.0, 0.0, 2e9], [1.0, 0.0, 2e9], [0.0, 1.0, 2e9]];
    let mesh = TriMeshRef {
        positions: &pos,
        indices: &[0, 1, 2],
        normals: None,
    };
    let mut skel = Skeleton::with_root("hips");
    let mut bind = meshforge::math::MAT4_IDENTITY;
    bind[13] = 1.0;
    skel.add_bone("spine", Some(0), bind).unwrap();
    assert_eq!(
        auto_weights_with(&mesh, &skel, &AutoWeightsOptions::default()).err(),
        Some(WeightsError::PositionTooLarge(0))
    );
}
