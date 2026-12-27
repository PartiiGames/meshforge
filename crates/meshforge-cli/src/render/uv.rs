//! `preview --uv`: the UV layout of a corner layer, one tile per object.
//!
//! The unit square (with a quarter grid) is framed in the tile; every face is
//! filled in its chart's colour (a chart is a set of faces joined across
//! edges whose two corners carry the same UVs on both sides), chart borders
//! (seams and open edges) are drawn in a darker shade of that colour, and
//! inner edges faintly. UVs are drawn as stored (glTF convention: v down,
//! origin top left, like the texture image). Faces whose UV winding is
//! mirrored are filled red, as back faces are in the 3D views. UVs outside the unit
//! square stay visible: the frame grows to include them.

use super::png;
use super::raster::{Canvas, Sv};
use super::{Png, BG, BORDER, LABEL};
use crate::error::{CliError, CliResult};
use meshforge::attr::AttrDomain;
use meshforge::command::Session;
use meshforge::Mesh;

const GRID: [u8; 3] = [72, 76, 84];
const SQUARE: [u8; 3] = [150, 155, 165];
const FLIPPED: [f32; 3] = [0.86, 0.32, 0.36];

/// A distinct colour per chart (golden-angle hues).
fn chart_colour(i: usize) -> [f32; 3] {
    let h = (0.35 + i as f32 * 0.618_034).fract() * 6.0;
    let (s, v) = (0.45, 0.85);
    let c = v * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    [r + m, g + m, b + m]
}

fn to_u8(c: [f32; 3]) -> [u8; 3] {
    c.map(|x| (x.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
}

fn find(p: &mut [u32], mut x: u32) -> u32 {
    while p[x as usize] != x {
        p[x as usize] = p[p[x as usize] as usize];
        x = p[x as usize];
    }
    x
}

/// Chart id per face slot (`u32::MAX` for dead slots) and the chart count.
pub fn charts(m: &Mesh, uv: &[[f32; 2]]) -> (Vec<u32>, usize) {
    let n = m.face_slots();
    let mut parent: Vec<u32> = (0..n as u32).collect();
    let at = |h: meshforge::HalfEdgeId| uv.get(h.index()).copied();
    for h in m.halfedges() {
        let t = m.twin(h);
        let (Some(f), Some(g)) = (m.face(h), m.face(t)) else {
            continue;
        };
        if f.index() >= g.index() {
            continue;
        }
        // Corner of h's start and of h's end (the next half-edge's start)
        // against the twin's corners at the same vertices.
        let same = at(h) == at(m.next(t)) && at(m.next(h)) == at(t);
        if same {
            let (a, b) = (find(&mut parent, f.raw()), find(&mut parent, g.raw()));
            if a != b {
                parent[a.max(b) as usize] = a.min(b);
            }
        }
    }
    let mut id = vec![u32::MAX; n];
    let mut count = 0usize;
    let mut root_id = vec![u32::MAX; n];
    for f in m.faces() {
        let r = find(&mut parent, f.raw()) as usize;
        if root_id[r] == u32::MAX {
            root_id[r] = count as u32;
            count += 1;
        }
        id[f.index()] = root_id[r];
    }
    (id, count)
}

/// Renders the UV layout of `layer` for each object in `names`.
pub fn render_uv(
    session: &Session,
    names: &[String],
    layer: &str,
    size: u32,
    labels: bool,
) -> CliResult<(Png, Vec<serde_json::Value>)> {
    if !(16..=4096).contains(&size) {
        return Err(CliError::usage(format!("--size {size} is out of range"))
            .hint("use a tile size between 16 and 4096 pixels"));
    }
    let size = size as usize;
    let mut tiles = Vec::new();
    let mut report = Vec::new();
    for n in names {
        let Some(o) = session.object(n) else {
            let avail: Vec<&str> = session.objects().iter().map(|o| o.name.as_str()).collect();
            return Err(CliError::usage(format!("no object named '{n}'"))
                .hint(format!("objects in the file: {}", avail.join(", "))));
        };
        // Linked copies share their mesh's layout.
        let ev;
        let m: &Mesh = if o.modifiers.is_empty() {
            o.stored_mesh()
        } else {
            ev = o.evaluated();
            &ev
        };
        let Some(uv) = m.attr(AttrDomain::Corner, layer).and_then(|a| a.as_vec2()) else {
            if names.len() == 1 {
                return Err(CliError::command(
                    "no_uv_layer",
                    format!("object '{n}' has no UV layer '{layer}'"),
                )
                .hint(format!(
                    "unwrap it first: {{\"op\":\"uv_unwrap\",\"object\":\"{n}\"}}, or pass --uv with the layer name it has"
                )));
            }
            report.push(serde_json::json!({"object": n, "layer": layer, "missing": true}));
            continue;
        };
        let (chart, count) = charts(m, uv);
        tiles.push(draw_tile(
            m,
            uv,
            &chart,
            size,
            labels,
            &format!("{} UV ({layer})", n.to_ascii_uppercase()),
        ));
        report.push(serde_json::json!({"object": n, "layer": layer, "charts": count}));
    }
    if tiles.is_empty() {
        return Err(CliError::command(
            "no_uv_layer",
            format!("no object has a UV layer '{layer}'"),
        )
        .hint("unwrap first with {\"op\":\"uv_unwrap\",\"object\":NAME}"));
    }
    let cols = tiles.len().min(4);
    let rows = tiles.len().div_ceil(cols);
    let (w, h) = (cols * size, rows * size);
    let mut img = Canvas::new(w, h, BG);
    for (k, t) in tiles.iter().enumerate() {
        let (ox, oy) = ((k % cols) * size, (k / cols) * size);
        for y in 0..size {
            let d = ((oy + y) * w + ox) * 3;
            img.rgb[d..d + size * 3].copy_from_slice(&t.rgb[y * size * 3..(y + 1) * size * 3]);
        }
    }
    for c in 1..cols {
        for y in 0..h {
            img.put(c * size, y, BORDER);
        }
    }
    for r in 1..rows {
        for x in 0..w {
            img.put(x, r * size, BORDER);
        }
    }
    Ok((
        Png {
            bytes: png::encode_rgb(w as u32, h as u32, &img.rgb),
            width: w as u32,
            height: h as u32,
            triangles: 0,
            back_faces_visible: 0,
            back_face_pixels: 0,
            back_faces_by_tile: Vec::new(),
            warnings: Vec::new(),
        },
        report,
    ))
}

fn draw_tile(
    m: &Mesh,
    uv: &[[f32; 2]],
    chart: &[u32],
    size: usize,
    labels: bool,
    label: &str,
) -> Canvas {
    let mut cv = Canvas::new(size, size, BG);
    // Frame: the unit square plus every UV.
    let (mut lo, mut hi) = ([0.0f32; 2], [1.0f32; 2]);
    for h in m.halfedges() {
        if m.face(h).is_some() {
            if let Some(p) = uv.get(h.index()) {
                if p[0].is_finite() && p[1].is_finite() {
                    for k in 0..2 {
                        lo[k] = lo[k].min(p[k]);
                        hi[k] = hi[k].max(p[k]);
                    }
                }
            }
        }
    }
    let ext = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(1e-6);
    let margin = 0.08;
    let s = size as f32 * (1.0 - 2.0 * margin) / ext;
    let (cx, cy) = ((lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5);
    let half = size as f32 * 0.5;
    // UVs are stored in the glTF convention (v down, origin top left), so
    // the image reads like the texture.
    let at = |p: [f32; 2]| Sv {
        x: (p[0] - cx) * s + half,
        y: (p[1] - cy) * s + half,
        z: 0.0,
    };
    for i in 0..=4 {
        let t = i as f32 * 0.25;
        let col = if i == 0 || i == 4 { SQUARE } else { GRID };
        cv.line(at([t, 0.0]), at([t, 1.0]), f32::INFINITY, col);
        cv.line(at([0.0, t]), at([1.0, t]), f32::INFINITY, col);
    }
    // Faces (fan triangulation of the UV polygon); each face gets a higher
    // depth than the last, so later faces overdraw earlier ones.
    for (k, f) in m.faces().enumerate() {
        let hs: Vec<_> = m.face_halfedges(f).collect();
        let ps: Vec<[f32; 2]> = hs
            .iter()
            .map(|h| uv.get(h.index()).copied().unwrap_or([0.0; 2]))
            .collect();
        let area: f32 = (0..ps.len())
            .map(|i| {
                let (a, b) = (ps[i], ps[(i + 1) % ps.len()]);
                a[0] * b[1] - b[0] * a[1]
            })
            .sum();
        let base = chart_colour(chart[f.index()] as usize);
        // A front-facing face is clockwise in stored (u, v) (v down).
        let col = if area > 0.0 {
            FLIPPED
        } else {
            base.map(|c| c * 0.75 + 0.05)
        };
        for i in 1..ps.len().saturating_sub(1) {
            let z = |mut v: Sv| {
                v.z = k as f32;
                v
            };
            let tri = [z(at(ps[0])), z(at(ps[i])), z(at(ps[i + 1]))];
            cv.triangle(tri, |_, _, _| col);
        }
    }
    // Edges: chart borders dark, inner edges faint.
    for h in m.halfedges() {
        let Some(f) = m.face(h) else { continue };
        let t = m.twin(h);
        let a = uv.get(h.index()).copied().unwrap_or([0.0; 2]);
        let b = uv.get(m.next(h).index()).copied().unwrap_or([0.0; 2]);
        let border = match m.face(t) {
            None => true,
            Some(g) => {
                chart[g.index()] != chart[f.index()]
                    || uv.get(t.index()).copied() != Some(b)
                    || uv.get(m.next(t).index()).copied() != Some(a)
            }
        };
        let base = chart_colour(chart[f.index()] as usize);
        let col = if border {
            to_u8(base.map(|c| c * 0.35))
        } else {
            to_u8(base.map(|c| c * 0.6))
        };
        cv.line(at(a), at(b), f32::INFINITY, col);
    }
    if labels {
        let scale = if size >= 384 { 2 } else { 1 };
        cv.text(6 * scale, 6 * scale, scale, label, LABEL);
    }
    cv
}
