use super::*;
use crate::attr::AttrDomain;
use crate::math::{cross, dot};

fn bt(t: &str, f: &Font, o: &TextOptions) -> TextBuild {
    build_text(t, f, o).unwrap()
}

fn pf(t: &str, f: &Font, o: &TextOptions) -> u64 {
    predict_faces(t, f, o).unwrap()
}

fn opts() -> TextOptions {
    TextOptions::default()
}

/// Signed volume of a closed mesh (fan triangulation of each face).
fn volume(m: &Mesh) -> f64 {
    let mut v = 0.0f64;
    for f in m.faces() {
        let p: Vec<Point3> = m.face_vertices(f).map(|x| m.position(x)).collect();
        for k in 1..p.len() - 1 {
            v += dot(p[0], cross(p[k], p[k + 1])) as f64 / 6.0;
        }
    }
    v
}

fn euler(m: &Mesh) -> i64 {
    m.num_vertices() as i64 - m.num_edges() as i64 + m.num_faces() as i64
}

/// Closed, manifold, no pinched vertices, outward, tagged, front faces +Z.
fn check_solid(m: &Mesh, what: &str) {
    check_solid_min_area(m, what, 1e-9);
}

/// The smallest area a face of built-in text `size` tall may have. Every ring
/// point sits on the font's integer grid (7168 units per cap height), so a
/// real triangle covers at least half a grid square; half of that is left for
/// f32 rounding. A fixed limit in m2 would refuse the thin but real caps a
/// bevel just under half the stroke width leaves on small text.
fn min_face_area(size: f32) -> f32 {
    let unit = size / 7168.0;
    0.25 * unit * unit
}

/// [`check_solid`] with the smallest face area allowed.
fn check_solid_min_area(m: &Mesh, what: &str, min_area: f32) {
    m.validate()
        .unwrap_or_else(|e| panic!("{what}: invalid mesh: {e:?}"));
    for e in m.edges() {
        assert!(!m.is_boundary_edge(e), "{what}: open edge {e:?}");
    }
    // No two vertices at one position: a pinch would duplicate a corner.
    let mut seen = std::collections::HashSet::new();
    for v in m.vertices() {
        let p = m.position(v);
        assert!(
            seen.insert(p.map(f32::to_bits)),
            "{what}: two vertices at {p:?} (pinched corner)"
        );
    }
    assert!(volume(m) > 0.0, "{what}: volume not positive (inside out)");
    let tags = m
        .attr(AttrDomain::Face, TAG_LAYER)
        .and_then(|a| a.as_i32())
        .expect("tag layer");
    for f in m.faces() {
        let t = tags[f.index()];
        let n = m.face_normal(f);
        match t {
            TAG_FRONT => assert!(n[2] > 0.999, "{what}: front face {f:?} normal {n:?}"),
            TAG_BACK => assert!(n[2] < -0.999, "{what}: back face {f:?} normal {n:?}"),
            TAG_SIDE => assert!(n[2].abs() < 1e-5, "{what}: side face {f:?} normal {n:?}"),
            TAG_BEVEL => assert!(
                n[2].abs() > 1e-4 && n[2].abs() < 0.9999,
                "{what}: bevel face {f:?} normal {n:?}"
            ),
            _ => panic!("{what}: face {f:?} has tag {t}"),
        }
        let area = m.face_area(f);
        assert!(
            area > min_area,
            "{what}: zero-area face {f:?} ({area:e} m2)"
        );
    }
}

/// The caps of `c` at `inset` grid units, on the grid: every triangle must
/// turn left, exactly (`f32` normals and areas depend on the size). Returns
/// the width of the narrowest shape's cap.
fn check_caps_on_the_grid(font: &Font, c: char, inset: f64, what: &str) -> i64 {
    let Some(src) = font.glyph(c, 8).unwrap() else {
        return i64::MAX;
    };
    let g = glyph_geom(&src, inset, &mut geom::Work::new(u64::MAX));
    assert_eq!(g.forced, 0, "{what} '{c}'");
    let mut narrowest = i64::MAX;
    for sh in &g.shapes {
        // The cap ring as `add_glyph_geom` places it.
        let ring: Vec<IP> = (sh.loops.iter().zip(&sh.miters))
            .flat_map(|(l, m)| l.iter().zip(m))
            .map(|(p, d)| inset_point(p, d, g.inset).map(|x| x as i64))
            .collect();
        assert_eq!(
            sh.tris.len(),
            ring.len() + 2 * (sh.loops.len() - 1) - 2,
            "{what} '{c}'"
        );
        let (mut sum, mut loops) = (0, 0);
        for t in &sh.tris {
            let t = t.map(|i| ring[i as usize]);
            let a = geom::area2(&t);
            assert!(a > 0, "{what} '{c}' inset {}: cap triangle {t:?}", g.inset);
            sum += a;
        }
        let mut at = 0;
        for l in &sh.loops {
            loops += geom::area2(&ring[at..at + l.len()]);
            at += l.len();
        }
        assert_eq!(sum, loops, "{what} '{c}': the cap's area");
        for k in 0..2 {
            let along = || ring.iter().map(|p| p[k]);
            narrowest = narrowest.min(along().max().unwrap() - along().min().unwrap());
        }
    }
    narrowest
}

/// [`check_caps_on_the_grid`] for every letter of `t` as `o` makes it.
fn check_text_caps_on_the_grid(t: &str, o: &TextOptions) -> i64 {
    let inset = grid_inset(o, o.size as f64 / Font::Builtin.grid_per_cap());
    t.chars()
        .map(|c| check_caps_on_the_grid(&Font::Builtin, c, inset, &format!("{t:?} {o:?}")))
        .min()
        .unwrap()
}

#[test]
fn every_cap_triangle_turns_left_on_the_grid() {
    for (c, _) in builtin::GLYPHS {
        for inset in [
            0.0, 1.0, 7.3, 100.0, 255.6, 400.0, 511.0, 511.2, 700.0, 1022.4,
        ] {
            check_caps_on_the_grid(&Font::Builtin, *c, inset, "glyph");
        }
    }
}

/// The same for the curved outlines of a loaded font, one with a hole and
/// one made of overlapping parts.
#[cfg(feature = "ttf")]
#[test]
fn every_cap_triangle_of_a_loaded_font_turns_left_on_the_grid() {
    let font = Font::Ttf(TtfFont::parse(fixture::font()).expect("generated font parses"));
    let cap = font.grid_per_cap();
    for c in ['O', 'H', 'I'] {
        assert!(!font.glyph(c, 8).unwrap().expect("a glyph").polys.is_empty());
        // Up to where a stroke of 100 of the 700 units of the cap height ends.
        for k in 0..=80 {
            let inset = cap * f64::from(k) / 1000.0;
            assert!(check_caps_on_the_grid(&font, c, inset, "loaded") > 0);
        }
    }
}

#[test]
fn glyph_table_is_well_formed() {
    let mut seen = std::collections::HashSet::new();
    for (c, rows) in builtin::GLYPHS {
        assert!(seen.insert(*c), "'{c}' defined twice");
        assert!((7..=9).contains(&rows.len()), "'{c}': {} rows", rows.len());
        let w = rows[0].len();
        assert!(w > 0);
        for r in *rows {
            assert_eq!(r.len(), w, "'{c}': ragged row {r:?}");
            assert!(
                r.bytes().all(|b| b"#.1379".contains(&b)),
                "'{c}': bad cell in {r:?}"
            );
        }
    }
    for c in ('A'..='Z').chain('a'..='z').chain('0'..='9') {
        assert!(builtin::glyph(c).is_some(), "missing '{c}'");
    }
    for c in ".,!?-+=:;'\"/()_".chars() {
        assert!(builtin::glyph(c).is_some(), "missing '{c}'");
    }
}

#[test]
fn every_builtin_glyph_is_a_closed_manifold_solid() {
    for (c, _) in builtin::GLYPHS {
        let s = c.to_string();
        let b = bt(&s, &Font::Builtin, &opts());
        assert_eq!(b.meshes.len(), 1, "'{c}'");
        let m = &b.meshes[0];
        check_solid(m, &format!("'{c}'"));
        assert_eq!(
            m.num_faces() as u64,
            pf(&s, &Font::Builtin, &opts()),
            "'{c}' prediction"
        );
    }
}

#[test]
fn holes_and_shells_have_the_right_topology() {
    // Euler characteristic of a closed surface: 2 per shell, -2 per hole.
    for (c, chi) in [
        ('l', 2),
        ('o', 0),
        ('O', 0),
        ('A', 0),
        ('a', 0),
        ('B', -2),
        ('8', -2),
        ('g', 0),
        ('i', 4),
        ('j', 4),
        ('!', 4),
        ('0', 2), // ring (0) plus the inner dot (2)
        (':', 4),
    ] {
        let b = bt(&c.to_string(), &Font::Builtin, &opts());
        assert_eq!(euler(&b.meshes[0]), chi, "'{c}'");
    }
}

#[test]
fn caps_have_the_area_of_the_glyph() {
    // 'o' (4 x 5 cells): 2 x 3 hole, 4 chamfered corners of half a cell.
    let o = TextOptions {
        size: 7.0,
        depth: 1.0,
        ..opts()
    };
    let m = &bt("o", &Font::Builtin, &o).meshes[0];
    let want = 20.0 - 6.0 - 4.0 * 0.5;
    assert!((volume(m) - want).abs() < 1e-4, "{} vs {want}", volume(m));
    let tags = m
        .attr(AttrDomain::Face, TAG_LAYER)
        .unwrap()
        .as_i32()
        .unwrap();
    let front: f32 = m
        .faces()
        .filter(|f| tags[f.index()] == TAG_FRONT)
        .map(|f| m.face_area(f))
        .sum();
    assert!((front as f64 - want).abs() < 1e-4);
}

#[test]
fn layout_alignment_and_lines() {
    let bb = |t: &str, o: &TextOptions| bt(t, &Font::Builtin, o).meshes[0].bounding_box().unwrap();
    let base = TextOptions {
        size: 1.0,
        depth: 0.5,
        ..opts()
    };
    let l = bb(
        "HI",
        &TextOptions {
            align: Align::Left,
            ..base
        },
    );
    assert!(l.min[0].abs() < 1e-6, "{l:?}");
    let r = bb(
        "HI",
        &TextOptions {
            align: Align::Right,
            ..base
        },
    );
    assert!(r.max[0].abs() < 1e-6, "{r:?}");
    let c = bb("HI", &base);
    assert!((c.min[0] + c.max[0]).abs() < 1e-5, "{c:?}");
    // Depth and cap height.
    assert!((c.min[2] + 0.25).abs() < 1e-6 && (c.max[2] - 0.25).abs() < 1e-6);
    assert!((c.max[1] - c.min[1] - 1.0).abs() < 1e-5, "{c:?}");
    let bl = bb(
        "H",
        &TextOptions {
            valign: VAlign::Baseline,
            ..base
        },
    );
    assert!(bl.min[1].abs() < 1e-6 && (bl.max[1] - 1.0).abs() < 1e-6);
    let top = bb(
        "H",
        &TextOptions {
            valign: VAlign::Top,
            ..base
        },
    );
    assert!(top.max[1].abs() < 1e-6);
    // Two lines: second baseline 11/7 below the first.
    let two = bt(
        "H\nH",
        &Font::Builtin,
        &TextOptions {
            valign: VAlign::Baseline,
            ..base
        },
    );
    assert_eq!(two.lines, 2);
    let b2 = two.meshes[0].bounding_box().unwrap();
    assert!((b2.min[1] + 11.0 / 7.0).abs() < 1e-5, "{b2:?}");
    assert!((two.height - (1.0 + 11.0 / 7.0)).abs() < 1e-5);
    // Letter spacing widens the line by (n - 1) x spacing.
    let w0 = bt("HHH", &Font::Builtin, &base).width;
    let w1 = bt(
        "HHH",
        &Font::Builtin,
        &TextOptions {
            letter_spacing: 0.5,
            ..base
        },
    )
    .width;
    assert!((w1 - w0 - 1.0).abs() < 1e-5, "{w0} {w1}");
}

#[test]
fn per_glyph_spaces_and_missing_characters() {
    let o = TextOptions {
        per_glyph: true,
        ..opts()
    };
    let b = bt("Hi é!", &Font::Builtin, &o);
    assert_eq!(b.meshes.len(), 3);
    assert_eq!(
        b.glyphs.iter().map(|g| g.ch).collect::<String>(),
        "Hi!".to_string()
    );
    assert_eq!(b.missing, vec!['é']);
    for m in &b.meshes {
        check_solid(m, "per glyph");
    }
    let empty = bt("  \n ", &Font::Builtin, &opts());
    assert!(empty.meshes.is_empty());
    assert_eq!(empty.lines, 2);
    let whole = bt("Sign 42!", &Font::Builtin, &opts());
    check_solid(&whole.meshes[0], "Sign 42!");
    assert_eq!(
        whole.meshes[0].num_faces() as u64,
        pf("Sign 42!", &Font::Builtin, &opts())
    );
}

#[test]
fn deterministic() {
    let t = "Shop: OPEN 24/7\nfresh bread (daily)";
    let a = bt(t, &Font::Builtin, &opts());
    let b = bt(t, &Font::Builtin, &opts());
    assert_eq!(a.meshes[0].positions(), b.meshes[0].positions());
}

/// Positions, faces and tags hash to a recorded value (native and wasm
/// alike: layout is integer cells times f64 scale, no transcendental calls).
#[test]
fn hash_is_recorded() {
    let b = bt(
        "Shop: OPEN 24/7\nfresh bread (daily)",
        &Font::Builtin,
        &opts(),
    );
    let m = &b.meshes[0];
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut eat = |x: u32| {
        for b in x.to_le_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x100_0000_01b3);
        }
    };
    for p in m.positions() {
        p.iter().for_each(|c| eat(c.to_bits()));
    }
    let tags = m
        .attr(AttrDomain::Face, TAG_LAYER)
        .unwrap()
        .as_i32()
        .unwrap();
    for f in m.faces() {
        m.face_vertices(f).for_each(|v| eat(v.raw()));
        eat(tags[f.index()] as u32);
    }
    let want = 0x72f2_a544_d75d_b394u64;
    if std::env::var_os("MESHFORGE_PRINT_HASHES").is_some() {
        eprintln!("text hash 0x{h:016x}");
    }
    assert_eq!(h, want, "text hash moved: 0x{h:016x}");
}

fn bevelled() -> TextOptions {
    TextOptions {
        bevel: 0.02,
        bevel_segments: 2,
        ..opts()
    }
}

#[test]
fn every_builtin_glyph_takes_a_bevel() {
    let o = bevelled();
    for (c, _) in builtin::GLYPHS {
        let s = c.to_string();
        let b = bt(&s, &Font::Builtin, &o);
        let m = &b.meshes[0];
        check_solid(m, &format!("bevelled '{c}'"));
        assert_eq!(b.forced_triangles, 0, "'{c}'");
        assert!(b.bevel_reduced.is_empty(), "'{c}' bevel reduced");
        assert_eq!(m.num_faces() as u64, pf(&s, &Font::Builtin, &o), "'{c}'");
        let tags = m
            .attr(AttrDomain::Face, TAG_LAYER)
            .unwrap()
            .as_i32()
            .unwrap();
        assert!(
            m.faces().any(|f| tags[f.index()] == TAG_BEVEL),
            "'{c}' has no bevel faces"
        );
    }
    // Same topology as without the bevel.
    for (c, chi) in [('o', 0), ('B', -2), ('i', 4), ('0', 2)] {
        let b = bt(&c.to_string(), &Font::Builtin, &o);
        assert_eq!(euler(&b.meshes[0]), chi, "bevelled '{c}'");
    }
}

#[test]
fn a_wide_bevel_is_narrowed_not_broken() {
    let o = TextOptions {
        bevel: 0.09,
        depth: 0.5,
        ..opts()
    };
    let b = bt("Hello, world!", &Font::Builtin, &o);
    check_solid(&b.meshes[0], "wide bevel");
    assert!(!b.bevel_reduced.is_empty());
    assert!(b.meshes[0].num_faces() as u64 <= pf("Hello, world!", &Font::Builtin, &o));
}

#[test]
fn union_handles_overlaps_and_holes() {
    // Two overlapping squares, and a square ring.
    let sq =
        |x0: i64, y0: i64, s: i64| vec![[x0, y0], [x0 + s, y0], [x0 + s, y0 + s], [x0, y0 + s]];
    let shapes = geom::union_nonzero(
        &[sq(0, 0, 10), sq(5, 5, 10)],
        &mut geom::Work::new(u64::MAX),
    );
    assert_eq!(shapes.len(), 1);
    assert!(shapes[0].holes.is_empty());
    assert_eq!(shapes[0].outer.len(), 8);
    assert_eq!(geom::area2(&shapes[0].outer), 2 * 175);
    // A ring: outer counter-clockwise, inner clockwise -> one hole.
    let mut inner = sq(3, 3, 4);
    inner.reverse();
    let shapes = geom::union_nonzero(&[sq(0, 0, 10), inner], &mut geom::Work::new(u64::MAX));
    assert_eq!(shapes.len(), 1);
    assert_eq!(shapes[0].holes.len(), 1);
    // Coincident edges (two squares side by side) merge into one rectangle.
    let shapes = geom::union_nonzero(
        &[sq(0, 0, 10), sq(10, 0, 10)],
        &mut geom::Work::new(u64::MAX),
    );
    assert_eq!(shapes.len(), 1);
    assert_eq!(shapes[0].outer.len(), 4);
    // Triangulating a ring gives n + 2h - 2 triangles covering its area.
    let r = geom::union_nonzero(
        &[sq(0, 0, 10), {
            let mut i = sq(3, 3, 4);
            i.reverse();
            i
        }],
        &mut geom::Work::new(u64::MAX),
    );
    let sh = &r[0];
    let mut id = 0u32;
    let mut lab = |l: &Vec<geom::IP>| -> Vec<(geom::IP, u32)> {
        l.iter()
            .map(|&p| {
                id += 1;
                (p, id - 1)
            })
            .collect()
    };
    let outer = lab(&sh.outer);
    let holes: Vec<_> = sh.holes.iter().map(&mut lab).collect();
    let pts: Vec<geom::IP> = sh.loops().flatten().copied().collect();
    let (tris, forced) = geom::triangulate(&outer, &holes, &mut geom::Work::new(u64::MAX));
    assert_eq!(forced, 0);
    assert_eq!(tris.len(), 8 + 2 - 2);
    let area: i128 = tris
        .iter()
        .map(|t| geom::area2(&[pts[t[0] as usize], pts[t[1] as usize], pts[t[2] as usize]]))
        .sum();
    assert_eq!(area, 2 * (100 - 16));
}

#[test]
fn sin_poly_matches_std() {
    for k in 0..=16 {
        let x = k as f64 / 16.0 * std::f64::consts::FRAC_PI_2;
        assert!((geom::sin_q(x) - x.sin()).abs() < 1e-15, "{x}");
    }
}

#[cfg(feature = "ttf")]
#[test]
fn truetype_font_glyphs_are_closed_with_holes_and_kerning() {
    let f = TtfFont::parse(fixture::font()).expect("generated font parses");
    assert_eq!(f.glyph_count(), 4);
    assert_eq!(f.cap_height(), 700.0);
    let font = Font::Ttf(f);
    let o = TextOptions {
        size: 0.7,
        depth: 0.1,
        valign: VAlign::Baseline,
        align: Align::Left,
        ..opts()
    };
    for (t, chi) in [("O", 0), ("H", 2), ("I", 2), ("OHI", 4)] {
        let b = bt(t, &font, &o);
        assert_eq!(b.forced_triangles, 0, "{t}");
        let m = &b.meshes[0];
        check_solid(m, t);
        assert_eq!(euler(m), chi, "{t}");
        assert_eq!(m.num_faces() as u64, pf(t, &font, &o), "{t}");
    }
    // Cap height = size: 'H' spans y 0..0.7 with size 0.7.
    let h = bt("H", &font, &o).meshes[0].bounding_box().unwrap();
    assert!(
        h.min[1].abs() < 1e-6 && (h.max[1] - 0.7).abs() < 1e-5,
        "{h:?}"
    );
    // 'H' is the union of three rectangles: area 2 x 70000 + 300 x 100 units.
    let vol = volume(&bt("H", &font, &o).meshes[0]);
    let want = (2.0 * 70000.0 + 30000.0) * 1e-6 * 0.1;
    assert!((vol - want).abs() < 1e-6, "{vol} vs {want}");
    // Kerning H-O is -100 units: "HO" is 0.1 narrower than H + O advances.
    let w = bt("HO", &font, &o).width;
    assert!((w - (0.6 + 0.7 - 0.1)).abs() < 1e-5, "{w}");
    // Missing characters are reported.
    let b = bt("OX", &font, &o);
    assert_eq!(b.missing, vec!['X']);
    // Bevelled curves: still closed, with bevel faces.
    let ob = TextOptions {
        bevel: 0.01,
        bevel_segments: 3,
        ..o
    };
    let b = bt("OHI", &font, &ob);
    assert!(b.bevel_reduced.is_empty());
    check_solid(&b.meshes[0], "bevelled OHI");
    assert_eq!(b.meshes[0].num_faces() as u64, pf("OHI", &font, &ob));
    assert!(TtfFont::parse(b"not a font".to_vec()).is_err());
}

/// Regression (minimised by the proptest): a bevel under one grid unit
/// rounded every bevel ring onto the side wall's ring, so "bevel" faces
/// stood vertical. Sub-grid bevels are now left out and narrow ones get
/// fewer rings.
#[test]
fn sub_grid_bevels_leave_no_vertical_bevel_faces() {
    for (t, depth_f, bevel_f, segs) in [
        ("'", 0.05, 0.000_402_081_85, 1),
        ("0", 0.05, 0.000_616_405_2, 1),
        ("(", 0.075_234_72, 0.000_402_081_85, 3),
        ("0", 0.05, 0.003, 3),
        ("H", 0.5, 0.004, 16),
        ("H", 0.5, 0.02, 16),
    ] {
        let size = 0.05;
        let o = TextOptions {
            size,
            depth: size * depth_f,
            bevel: size * depth_f * bevel_f,
            bevel_segments: segs,
            letter_spacing: 0.0,
            ..opts()
        };
        let b = bt(t, &Font::Builtin, &o);
        let m = b.meshes.first().expect("a mesh");
        check_solid(m, &format!("{t:?} {o:?}"));
    }
    assert_eq!(bevel_segments_for(0.5, 3), 1);
    assert_eq!(bevel_segments_for(2.0, 3), 1);
    assert_eq!(bevel_segments_for(8.0, 3), 3);
    assert_eq!(bevel_segments_for(8.0, 16), 3);
    assert_eq!(bevel_segments_for(1000.0, 16), 16);
}

/// Found by the random test below (feature run of 2026-12-28): the bevel is a
/// hair under the stroke width, so half of it leaves a cap two grid units wide
/// on the dot of the "!". Thin, but closed and real.
#[test]
fn bevel_of_almost_half_the_stroke_leaves_a_thin_real_cap() {
    for (size, depth, bevel) in [
        (0.05, 0.01714189, 0.0071313875),
        (0.13246503, 0.04541402, 0.01889319),
    ] {
        let o = TextOptions {
            size,
            depth,
            bevel,
            bevel_segments: 1,
            letter_spacing: 0.005105386,
            ..opts()
        };
        let b = bt("!", &Font::Builtin, &o);
        assert_eq!(b.bevel_reduced, ['!']);
        check_solid_min_area(&b.meshes[0], "thin cap", min_face_area(size));
        assert_eq!(check_text_caps_on_the_grid("!", &o), 2, "grid units wide");
    }
}

/// Reproducible proptest config: `PROPTEST_CASES` (default 48) sets the case
/// count, `PROPTEST_RNG_SEED` the seed. Without a seed one is drawn and
/// printed, so a failing run's log says how to replay it exactly.
fn replayable_config() -> proptest::prelude::ProptestConfig {
    use std::hash::{BuildHasher, Hasher};
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(48);
    let seed = std::env::var("PROPTEST_RNG_SEED")
        .ok()
        .map(|v| {
            v.parse()
                .unwrap_or_else(|_| panic!("PROPTEST_RNG_SEED={v:?} is not a u64"))
        })
        .unwrap_or_else(|| {
            std::collections::hash_map::RandomState::new()
                .build_hasher()
                .finish()
        });
    eprintln!("proptest: replay with PROPTEST_RNG_SEED={seed} PROPTEST_CASES={cases}");
    proptest::prelude::ProptestConfig {
        cases,
        rng_seed: proptest::test_runner::RngSeed::Fixed(seed),
        ..Default::default()
    }
}

proptest::proptest! {
    #![proptest_config(replayable_config())]
    /// Random strings, sizes and bevels: always closed, manifold, outward.
    #[test]
    fn random_text_is_always_a_closed_solid(
        t in "[A-Za-z0-9.,!?:;'()/_+= -]{1,10}",
        size in 0.05f32..3.0,
        depth_f in 0.05f32..1.0,
        bevel_f in 0.0f32..0.6,
        segs in 1u32..4,
        spacing in -0.1f32..0.5,
    ) {
        let o = TextOptions {
            size,
            depth: size * depth_f,
            bevel: size * depth_f * bevel_f,
            bevel_segments: segs,
            letter_spacing: spacing,
            ..opts()
        };
        check_text_caps_on_the_grid(&t, &o);
        let b = bt(&t, &Font::Builtin, &o);
        if let Some(m) = b.meshes.first() {
            check_solid_min_area(m, &format!("{t:?} {o:?}"), min_face_area(size));
            proptest::prop_assert!(m.num_faces() as u64 <= pf(&t, &Font::Builtin, &o));
            proptest::prop_assert_eq!(b.forced_triangles, 0);
        }
    }
}

/// CFF (PostScript-outline) fonts are refused when loaded.
#[cfg(feature = "ttf")]
#[test]
fn cff_fonts_are_refused() {
    let e = TtfFont::parse(fixture::cff_font()).unwrap_err();
    assert!(matches!(e, FontError::Unsupported(_)), "{e}");
    assert!(e.to_string().contains("CFF"), "{e}");
}

/// Hostile glyphs fail fast with a clear error; ordinary glyphs of the same
/// font still build.
#[cfg(feature = "ttf")]
#[test]
fn hostile_glyphs_are_refused_in_bounded_time() {
    let font = Font::Ttf(TtfFont::parse(fixture::stress_font()).expect("parses"));
    let t0 = std::time::Instant::now();
    for (c, segs) in [('P', 8), ('C', 8), ('N', 8), ('E', 8), ('W', 8), ('W', 64)] {
        let o = TextOptions {
            curve_segments: segs,
            ..opts()
        };
        let t = c.to_string();
        let e = build_text(&t, &font, &o).unwrap_err();
        assert!(
            matches!(e, TextError::GlyphTooComplex { ch, points } if ch == c && points > MAX_GLYPH_POINTS),
            "{c}: {e}"
        );
        assert_eq!(predict_faces(&t, &font, &o).unwrap_err(), e);
        assert!(e.to_string().contains("too complex"), "{e}");
    }
    // Under the point cap but a self-crossing zigzag: builds or runs out
    // of work, either way in bounded time and without panicking.
    let o = TextOptions {
        curve_segments: 1,
        bevel: 0.01,
        ..opts()
    };
    match build_text("W", &font, &o) {
        Ok(_) | Err(TextError::TooMuchWork { .. }) => {}
        Err(e) => panic!("unexpected {e}"),
    }
    check_solid(&bt("I", &font, &opts()).meshes[0], "I");
    // Many distinct glyphs: the points loaded per call are capped, so the
    // memory stays bounded. Map 10 000 characters to one big glyph.
    let big = Font::Ttf(TtfFont::parse(fixture::many_big_glyphs_font()).expect("parses"));
    let text: String = (0..3000u32)
        .filter_map(|k| char::from_u32(0x4E00 + k))
        .collect();
    let e = build_text(&text, &big, &opts()).unwrap_err();
    assert!(matches!(e, TextError::TooMuchWork { .. }), "{e}");
    assert!(matches!(
        predict_faces(&text, &big, &opts()),
        Err(TextError::TooMuchWork { .. })
    ));
    let secs = t0.elapsed().as_secs_f64();
    // Generous for debug builds and slow machines; the release build takes
    // a fraction of this.
    assert!(secs < 60.0, "took {secs} s");
}

#[cfg(feature = "ttf")]
proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(64))]
    /// Damaged font bytes never panic: they fail to parse, leave glyphs out,
    /// or report an error.
    #[test]
    fn damaged_fonts_never_panic(
        flips in proptest::collection::vec((0usize..4096, proptest::num::u8::ANY), 1..16),
        bevel in proptest::bool::ANY,
    ) {
        let mut data = fixture::font();
        let n = data.len();
        for (i, b) in flips {
            data[i % n] = b;
        }
        if let Ok(f) = TtfFont::parse(data) {
            let font = Font::Ttf(f);
            let o = TextOptions {
                bevel: if bevel { 0.02 } else { 0.0 },
                ..opts()
            };
            let _ = predict_faces("HOI", &font, &o);
            let _ = build_text("HOI OH", &font, &o);
        }
    }
}
#[test]
fn an_inset_past_the_middle_is_rejected() {
    // A square inset by more than half its width maps onto a turned copy of
    // itself (same orientation): the bevel must still be narrowed.
    let src = Font::Builtin.glyph('.', 8).unwrap().unwrap();
    for inset in [600.0, 1024.0, 5000.0] {
        let g = glyph_geom(&src, inset, &mut geom::Work::new(u64::MAX));
        assert!(g.reduced && g.inset < 512.0, "{inset} -> {}", g.inset);
    }
}

/// Fuzz review: an Apple (v1) `kern` table whose second subtable's length
/// runs past the table (ttf-parser sizes the read from it before checking)
/// still parses; kerning is then skipped. With correct lengths both
/// subtables kern.
#[cfg(feature = "ttf")]
#[test]
fn damaged_apple_kern_table_parses_without_kerning() {
    let good = Font::Ttf(TtfFont::parse(fixture::aat_kern_font(22)).expect("parses"));
    let (ho, oh) = (good.kerning('H', 'O'), good.kerning('O', 'H'));
    assert!(ho < 0.0 && oh == ho / 2.0, "{ho} {oh}");
    let bad = Font::Ttf(TtfFont::parse(fixture::aat_kern_font(u32::MAX)).expect("parses"));
    assert_eq!(bad.kerning('H', 'O'), 0.0);
    assert_eq!(bad.kerning('O', 'H'), 0.0);
    // Text still builds, unkerned: "HO" is H + O advances wide.
    let o = TextOptions {
        size: 0.7,
        depth: 0.1,
        ..opts()
    };
    let w = bt("HO", &bad, &o).width;
    assert!((w - (0.6 + 0.7)).abs() < 1e-5, "{w}");
}
