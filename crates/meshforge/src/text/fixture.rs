//! Tiny fonts generated in code, for tests and examples (no font files in
//! the repo):
//!
//! * [`font`]: TrueType; glyphs .notdef, 'O' (quadratic ring with a hole),
//!   'H' (three overlapping rectangles, unioned by the nonzero rule), 'I';
//!   a kern pair H-O of -100 units. 1000 units per em; cap height 700.
//! * [`cff_font`]: OpenType with CFF outlines; 'I' (a rectangle) and 'O'
//!   (cubic ring with a hole).
//! * [`stress_font`]: TrueType with hostile glyphs for the complexity caps.
//! * [`cff_stress_font`]: OpenType (CFF) with a glyph built from one
//!   subroutine called thousands of times.
//! * [`cff_fanout_font`]: OpenType (CFF) with subroutines calling
//!   subroutines 30 times each, 9 levels deep.

fn be16(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_be_bytes());
}
fn be32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_be_bytes());
}

/// One simple glyph from contours of (x, y, on_curve).
fn glyph(contours: &[Vec<(i16, i16, bool)>]) -> Vec<u8> {
    let mut g = Vec::new();
    let pts: Vec<&(i16, i16, bool)> = contours.iter().flatten().collect();
    let xs = pts.iter().map(|p| p.0);
    let ys = pts.iter().map(|p| p.1);
    be16(&mut g, contours.len() as u16);
    for v in [xs.clone().min(), ys.clone().min(), xs.max(), ys.max()] {
        be16(&mut g, v.unwrap() as u16);
    }
    let mut end = 0u16;
    for c in contours {
        end += c.len() as u16;
        be16(&mut g, end - 1);
    }
    be16(&mut g, 0); // no instructions
    for p in &pts {
        g.push(p.2 as u8); // on-curve bit; x and y as i16 deltas
    }
    let (mut px, mut py) = (0i16, 0i16);
    for p in &pts {
        be16(&mut g, (p.0 - px) as u16);
        px = p.0;
    }
    for p in &pts {
        be16(&mut g, (p.1 - py) as u16);
        py = p.1;
    }
    while g.len() % 4 != 0 {
        g.push(0);
    }
    g
}

fn rect(x0: i16, y0: i16, x1: i16, y1: i16) -> Vec<(i16, i16, bool)> {
    // Clockwise (TrueType outer contours).
    vec![
        (x0, y0, true),
        (x0, y1, true),
        (x1, y1, true),
        (x1, y0, true),
    ]
}

/// One composite glyph: each part is (glyph id, dx, dy).
fn composite(parts: &[(u16, i16, i16)]) -> Vec<u8> {
    let mut g = Vec::new();
    be16(&mut g, (-1i16) as u16);
    for v in [0i16, 0, 1000, 1000] {
        be16(&mut g, v as u16);
    }
    for (k, &(gid, dx, dy)) in parts.iter().enumerate() {
        // ARG_1_AND_2_ARE_WORDS | ARGS_ARE_XY_VALUES (| MORE_COMPONENTS).
        let more = if k + 1 < parts.len() { 0x20 } else { 0 };
        be16(&mut g, 0x0003 | more);
        be16(&mut g, gid);
        be16(&mut g, dx as u16);
        be16(&mut g, dy as u16);
    }
    while g.len() % 4 != 0 {
        g.push(0);
    }
    g
}

/// cmap (format 12), head, hhea, hmtx and maxp for `advances.len()` glyphs.
fn common_tables(advances: &[u16], groups: &[(char, u32)]) -> Vec<(&'static [u8; 4], Vec<u8>)> {
    let n = advances.len() as u16;
    let mut head = Vec::new();
    be32(&mut head, 0x0001_0000);
    be32(&mut head, 0x0001_0000);
    be32(&mut head, 0);
    be32(&mut head, 0x5F0F_3CF5);
    be16(&mut head, 0);
    be16(&mut head, 1000); // units per em
    head.extend_from_slice(&[0; 16]); // created, modified
    for v in [0i16, 0, 600, 700] {
        be16(&mut head, v as u16);
    }
    be16(&mut head, 0);
    be16(&mut head, 8);
    be16(&mut head, 2);
    be16(&mut head, 1); // long loca
    be16(&mut head, 0);
    let mut hhea = Vec::new();
    be32(&mut hhea, 0x0001_0000);
    for v in [800i16, -200, 0] {
        be16(&mut hhea, v as u16);
    }
    hhea.extend_from_slice(&[0; 24]);
    be16(&mut hhea, n);
    // maxp version 0.5 (numGlyphs only): enough for ttf-parser.
    let mut maxp = Vec::new();
    be32(&mut maxp, 0x0000_5000);
    be16(&mut maxp, n);
    let mut hmtx = Vec::new();
    for &adv in advances {
        be16(&mut hmtx, adv);
        be16(&mut hmtx, 0);
    }
    let mut cmap = Vec::new();
    be16(&mut cmap, 0);
    be16(&mut cmap, 1);
    be16(&mut cmap, 3);
    be16(&mut cmap, 10);
    be32(&mut cmap, 12);
    let mut groups = groups.to_vec();
    groups.sort();
    be16(&mut cmap, 12);
    be16(&mut cmap, 0);
    be32(&mut cmap, 16 + 12 * groups.len() as u32);
    be32(&mut cmap, 0);
    be32(&mut cmap, groups.len() as u32);
    for (c, g) in groups {
        be32(&mut cmap, c as u32);
        be32(&mut cmap, c as u32);
        be32(&mut cmap, g);
    }
    vec![
        (b"cmap", cmap),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", hmtx),
        (b"maxp", maxp),
    ]
}

/// glyf and loca for these glyph programs.
fn glyf_tables(glyphs: &[Vec<u8>]) -> Vec<(&'static [u8; 4], Vec<u8>)> {
    let mut glyf = Vec::new();
    let mut loca = Vec::new();
    for g in glyphs {
        be32(&mut loca, glyf.len() as u32);
        glyf.extend_from_slice(g);
    }
    be32(&mut loca, glyf.len() as u32);
    vec![(b"glyf", glyf), (b"loca", loca)]
}

/// The sfnt container: tables sorted by tag, 4-byte aligned.
fn sfnt(version: u32, mut tables: Vec<(&'static [u8; 4], Vec<u8>)>) -> Vec<u8> {
    tables.sort_by(|a, b| a.0.cmp(b.0));
    let mut out = Vec::new();
    be32(&mut out, version);
    be16(&mut out, tables.len() as u16);
    be16(&mut out, 128);
    be16(&mut out, 3);
    be16(&mut out, (tables.len() as u16 * 16).saturating_sub(128));
    let mut offset = 12 + 16 * tables.len() as u32;
    let mut body = Vec::new();
    for (tag, data) in &tables {
        out.extend_from_slice(*tag);
        be32(&mut out, 0);
        be32(&mut out, offset);
        be32(&mut out, data.len() as u32);
        let mut d = data.clone();
        while d.len() % 4 != 0 {
            d.push(0);
        }
        offset += d.len() as u32;
        body.extend_from_slice(&d);
    }
    out.extend_from_slice(&body);
    out
}

/// The TrueType test font's bytes.
pub fn font() -> Vec<u8> {
    let o_outer = vec![
        (300, 0, true),
        (0, 0, false),
        (0, 350, true),
        (0, 700, false),
        (300, 700, true),
        (600, 700, false),
        (600, 350, true),
        (600, 0, false),
    ];
    let o_inner = vec![
        (300, 150, true),
        (450, 150, false),
        (450, 350, true),
        (450, 550, false),
        (300, 550, true),
        (150, 550, false),
        (150, 350, true),
        (150, 150, false),
    ];
    let glyphs = [
        Vec::new(),
        glyph(&[o_outer, o_inner]),
        glyph(&[
            rect(0, 0, 100, 700),
            rect(400, 0, 500, 700),
            rect(50, 300, 450, 400),
        ]),
        glyph(&[rect(0, 0, 100, 700)]),
    ];
    let mut kern = Vec::new();
    be16(&mut kern, 0);
    be16(&mut kern, 1);
    be16(&mut kern, 0);
    be16(&mut kern, 6 + 8 + 6);
    be16(&mut kern, 0x0001);
    be16(&mut kern, 1);
    be16(&mut kern, 6);
    be16(&mut kern, 0);
    be16(&mut kern, 0);
    be16(&mut kern, 2);
    be16(&mut kern, 1);
    be16(&mut kern, (-100i16) as u16);
    let mut t = common_tables(&[500, 700, 600, 200], &[('H', 2), ('I', 3), ('O', 1)]);
    t.extend(glyf_tables(&glyphs));
    t.push((b"kern", kern));
    sfnt(0x0001_0000, t)
}

/// Hostile glyphs, each past [`MAX_GLYPH_POINTS`](super::MAX_GLYPH_POINTS)
/// one way or another:
///
/// * 'P': one simple contour of 65 000 points (the format's limit);
/// * 'W': 30 000 points alternating on and off the curve, so 15 000 real
///   curves (past the cap once flattened into a few pieces each);
/// * 'C': a composite of 20 000 copies of a 4-point rectangle;
/// * 'N': composites nested 12 deep, each using the level below 4 times
///   (4^12 rectangles if drawn);
/// * 'E': composites nested 31 deep, 4 parts each, over an empty glyph
///   (4^31 parts and no points);
/// * 'I': an ordinary rectangle.
pub fn stress_font() -> Vec<u8> {
    let mut glyphs: Vec<Vec<u8>> = vec![Vec::new(), glyph(&[rect(0, 0, 100, 700)])];
    // 'P' (2): 65 000 points on a circle-ish polygon.
    let n = 65_000usize;
    let ring: Vec<(i16, i16, bool)> = (0..n)
        .map(|k| {
            let t = k as f64 / n as f64 * std::f64::consts::TAU;
            (
                (500.0 - 450.0 * t.cos()) as i16,
                (350.0 + 340.0 * t.sin()) as i16,
                true,
            )
        })
        .collect();
    glyphs.push(glyph(&[ring]));
    // 'W' (3): zigzag of curves along a band.
    let m = 30_000usize;
    let mut zig: Vec<(i16, i16, bool)> = (0..m / 2)
        .map(|k| {
            let x = (k * 30_000 / (m / 2)) as i16;
            (x, if k % 2 == 0 { 0 } else { 700 }, k % 2 == 0)
        })
        .collect();
    zig.extend((0..m / 2).rev().map(|k| {
        let x = (k * 30_000 / (m / 2)) as i16;
        (x, if k % 2 == 0 { -100 } else { -800 }, k % 2 == 0)
    }));
    glyphs.push(glyph(&[zig]));
    // 'C' (4): 20 000 parts.
    let parts: Vec<(u16, i16, i16)> = (0..20_000).map(|k| (1, (k % 100) as i16, 0)).collect();
    glyphs.push(composite(&parts));
    // 'N' (5..=16): level k uses level k-1 four times; level 0 uses 'I'.
    let first = glyphs.len() as u16;
    for level in 0..12u16 {
        let child = if level == 0 { 1 } else { first + level - 1 };
        glyphs.push(composite(&[
            (child, 0, 0),
            (child, 10, 0),
            (child, 20, 0),
            (child, 30, 0),
        ]));
    }
    let top = glyphs.len() as u32 - 1;
    // 'E': 31 levels, each using the level below 4 times, over an EMPTY
    // leaf glyph: no points at all, but 4^31 parts to visit.
    let empty = glyphs.len() as u16;
    glyphs.push(Vec::new());
    for level in 0..31u16 {
        let child = if level == 0 { empty } else { empty + level };
        glyphs.push(composite(&[
            (child, 0, 0),
            (child, 1, 0),
            (child, 2, 0),
            (child, 3, 0),
        ]));
    }
    let e_top = glyphs.len() as u32 - 1;
    let advances = vec![500u16; glyphs.len()];
    let mut t = common_tables(
        &advances,
        &[
            ('I', 1),
            ('P', 2),
            ('W', 3),
            ('C', 4),
            ('N', top),
            ('E', e_top),
        ],
    );
    t.extend(glyf_tables(&glyphs));
    sfnt(0x0001_0000, t)
}

/// A TrueType font mapping the 3000 characters from U+4E00 all to one
/// glyph of 20 002 points (under the per-glyph cap): a long text of them
/// would load 60 million points without the per-call cap.
pub fn many_big_glyphs_font() -> Vec<u8> {
    let n = 20_000i16;
    let mut zig: Vec<(i16, i16, bool)> = (0..n)
        .map(|k| (k, if k % 2 == 0 { 0 } else { 10 }, true))
        .collect();
    zig.push((n - 1, -10, true));
    zig.push((0, -10, true));
    let glyphs = vec![Vec::new(), glyph(&[zig])];
    let groups: Vec<(char, u32)> = (0..3000u32)
        .filter_map(|k| char::from_u32(0x4E00 + k))
        .map(|c| (c, 1))
        .collect();
    let mut t = common_tables(&[500, 500], &groups);
    t.extend(glyf_tables(&glyphs));
    sfnt(0x0001_0000, t)
}

/// A Type 2 charstring number (the 3-byte form for every value).
fn cs_num(v: &mut Vec<u8>, x: i16) {
    v.push(28);
    be16(v, x as u16);
}

/// A charstring from (operands, operator) steps, ending with endchar.
fn charstring(steps: &[(&[i16], u8)]) -> Vec<u8> {
    let mut v = Vec::new();
    for (args, op) in steps {
        for &a in *args {
            cs_num(&mut v, a);
        }
        v.push(*op);
    }
    v.push(14); // endchar
    v
}

/// A CFF INDEX with 2-byte offsets.
fn cff_index(items: &[Vec<u8>]) -> Vec<u8> {
    let mut v = Vec::new();
    be16(&mut v, items.len() as u16);
    if items.is_empty() {
        return v;
    }
    v.push(2);
    let mut off = 1u16;
    be16(&mut v, off);
    for it in items {
        off += it.len() as u16;
        be16(&mut v, off);
    }
    for it in items {
        v.extend_from_slice(it);
    }
    v
}

/// The OpenType (CFF outlines) test font's bytes: 'I' a 100 x 700
/// rectangle, 'O' a ring of cubic curves with a hole. Counter-clockwise
/// outer contours, as CFF fonts draw them.
pub fn cff_font() -> Vec<u8> {
    const RMOVETO: u8 = 21;
    const RLINETO: u8 = 5;
    const RRCURVETO: u8 = 8;
    let notdef = charstring(&[]);
    let i = charstring(&[(&[0, 0], RMOVETO), (&[100, 0, 0, 700, -100, 0], RLINETO)]);
    let o = charstring(&[
        (&[300, 0], RMOVETO),
        (
            &[165, 0, 135, 185, 0, 165, 0, 165, -135, 185, -165, 0],
            RRCURVETO,
        ),
        (
            &[-165, 0, -135, -185, 0, -165, 0, -165, 135, -185, 165, 0],
            RRCURVETO,
        ),
        (&[0, 150], RMOVETO),
        (&[-80, 0, -70, 120, 0, 80, 0, 80, 70, 120, 80, 0], RRCURVETO),
        (
            &[80, 0, 70, -120, 0, -80, 0, -80, -70, -120, -80, 0],
            RRCURVETO,
        ),
    ]);
    otf(
        &[notdef, i, o],
        &[],
        &[500, 200, 700],
        &[('I', 1), ('O', 2)],
    )
}

/// An OpenType (CFF) font with a glyph 'S' that calls one global
/// subroutine 2500 times, each drawing 24 lines: 60 000 points from a few
/// kilobytes (past [`MAX_GLYPH_POINTS`](super::MAX_GLYPH_POINTS)); and an
/// ordinary 'I'.
pub fn cff_stress_font() -> Vec<u8> {
    const RMOVETO: u8 = 21;
    const RLINETO: u8 = 5;
    const CALLGSUBR: u8 = 29;
    const RETURN: u8 = 11;
    // The subroutine: 24 short lines (a staircase), then return.
    let mut subr = Vec::new();
    for k in 0..24 {
        let (dx, dy) = if k % 2 == 0 { (1, 0) } else { (0, 1) };
        cs_num(&mut subr, dx);
        cs_num(&mut subr, dy);
    }
    subr.push(RLINETO);
    subr.push(RETURN);
    let i = charstring(&[(&[0, 0], RMOVETO), (&[100, 0, 0, 700, -100, 0], RLINETO)]);
    let mut s = Vec::new();
    cs_num(&mut s, 0);
    cs_num(&mut s, 0);
    s.push(RMOVETO);
    for _ in 0..2500 {
        // Subroutine 0: with fewer than 1240 subroutines the bias is 107.
        cs_num(&mut s, -107);
        s.push(CALLGSUBR);
    }
    s.push(14); // endchar
    otf(
        &[charstring(&[]), i, s],
        &[subr],
        &[500, 200, 700],
        &[('I', 1), ('S', 2)],
    )
}

/// An OpenType (CFF) font whose glyph 'F' calls global subroutine 0, which
/// calls subroutine 1 thirty times, and so on 9 levels down (30^8 calls,
/// each final one drawing a line): a few hundred bytes, unbounded work for
/// a plain interpreter. And an ordinary 'I'.
pub fn cff_fanout_font() -> Vec<u8> {
    const RMOVETO: u8 = 21;
    const RLINETO: u8 = 5;
    const CALLGSUBR: u8 = 29;
    const RETURN: u8 = 11;
    let levels = 9i16;
    let mut subrs = Vec::new();
    for k in 0..levels {
        let mut sub = Vec::new();
        if k + 1 < levels {
            for _ in 0..30 {
                cs_num(&mut sub, k + 1 - 107);
                sub.push(CALLGSUBR);
            }
        } else {
            cs_num(&mut sub, 1);
            cs_num(&mut sub, 0);
            sub.push(RLINETO);
        }
        sub.push(RETURN);
        subrs.push(sub);
    }
    let i = charstring(&[(&[0, 0], RMOVETO), (&[100, 0, 0, 700, -100, 0], RLINETO)]);
    let mut f = Vec::new();
    cs_num(&mut f, 0);
    cs_num(&mut f, 0);
    f.push(RMOVETO);
    cs_num(&mut f, -107);
    f.push(CALLGSUBR);
    f.push(14);
    otf(
        &[charstring(&[]), i, f],
        &subrs,
        &[500, 200, 700],
        &[('I', 1), ('F', 2)],
    )
}

/// An OpenType font from CFF charstrings and global subroutines.
fn otf(
    glyphs: &[Vec<u8>],
    gsubrs: &[Vec<u8>],
    advances: &[u16],
    groups: &[(char, u32)],
) -> Vec<u8> {
    let charstrings = cff_index(glyphs);
    let gsubr_index = cff_index(gsubrs);
    // Private DICT: defaultWidthX 0 (operand 0 is byte 139).
    let private = vec![139u8, 20];
    // Layout: header 4, Name INDEX, Top DICT INDEX (fixed size), String
    // INDEX (empty), Global Subr INDEX, CharStrings, Private.
    let name = cff_index(&[b"T".to_vec()]);
    let top_len = 5 + 1 + 5 + 5 + 1; // CharStrings op 17, Private op 18
    let top_index_len = 2 + 1 + 2 * 2 + top_len;
    let cs_off = (4 + name.len() + top_index_len + 2 + gsubr_index.len()) as i32;
    let pr_off = cs_off + charstrings.len() as i32;
    let mut top = Vec::new();
    let int5 = |v: &mut Vec<u8>, x: i32| {
        v.push(29);
        v.extend_from_slice(&x.to_be_bytes());
    };
    int5(&mut top, cs_off);
    top.push(17);
    int5(&mut top, private.len() as i32);
    int5(&mut top, pr_off);
    top.push(18);
    assert_eq!(top.len(), top_len);
    let mut cff = vec![1u8, 0, 4, 2];
    cff.extend(name);
    cff.extend(cff_index(&[top]));
    cff.extend(cff_index(&[]));
    cff.extend(gsubr_index);
    assert_eq!(cff.len() as i32, cs_off);
    cff.extend(charstrings);
    cff.extend(private);
    let mut t = common_tables(advances, groups);
    t.push((b"CFF ", cff));
    sfnt(0x4F54_544F, t)
}
