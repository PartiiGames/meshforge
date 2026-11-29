//! `render-preview`: a CPU software rasteriser so an agent can look at a mesh.
//!
//! Orthographic views framed on the geometry, z-buffer, Lambert shading with
//! the same normals the GLB export writes (flat, smooth, auto by angle, or
//! keep) and the faces' material base colours (unmaterialed faces grey),
//! with a fill light and a rim light, a depth cue (fog along the view axis
//! and dark outlines where the depth jumps, so stacked parts read apart in
//! top views), optional wireframe of the
//! polygon edges, selection highlight, visible back faces drawn as a
//! magenta/black diagonal hatch (a pattern no material colour can produce,
//! so flipped normals and open geometry seen from inside stand out on any
//! material, and are counted), a small world-axis gizmo and a label per view. Views are
//! tiled into one PNG. Single-threaded and free of randomness, so the same
//! input gives the same bytes.

pub mod font;
pub mod png;
mod raster;
pub mod uv;

use crate::apidoc::nearest;
use crate::error::{CliError, CliResult};
use meshforge::attr::{AttrDomain, MATERIAL, NORMAL};
use meshforge::command::{schema, Domain, Session};
use meshforge::ops::{corner_normals, NormalMode};
use meshforge::Mesh;
use raster::{Canvas, Rgb, Sv, NO_ID};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Front,
    Back,
    Right,
    Left,
    ThreeQuarter,
    Top,
    Bottom,
}

pub const VIEW_NAMES: &[&str] = &[
    "front",
    "back",
    "side",
    "right",
    "left",
    "iso",
    "three-quarter",
    "top",
    "bottom",
];

impl View {
    pub fn parse(s: &str) -> CliResult<View> {
        Ok(
            match s.trim().to_ascii_lowercase().replace('_', "-").as_str() {
                "front" => View::Front,
                "back" => View::Back,
                "side" | "right" => View::Right,
                "left" => View::Left,
                "three-quarter" | "threequarter" | "3/4" | "34" | "iso" => View::ThreeQuarter,
                "top" => View::Top,
                "bottom" => View::Bottom,
                other => {
                    let near = nearest(other, VIEW_NAMES.iter().copied(), 2);
                    let mut h = format!("valid views: {}", VIEW_NAMES.join(", "));
                    if !near.is_empty() {
                        h = format!("did you mean '{}'? {h}", near.join("' or '"));
                    }
                    return Err(CliError::usage(format!("unknown view '{other}'")).hint(h));
                }
            },
        )
    }

    /// Canonical name.
    pub fn name(self) -> &'static str {
        match self {
            View::Front => "front",
            View::Back => "back",
            View::Right => "side",
            View::Left => "left",
            View::ThreeQuarter => "iso",
            View::Top => "top",
            View::Bottom => "bottom",
        }
    }

    fn label(self) -> &'static str {
        match self {
            View::Front => "FRONT (+Z)",
            View::Back => "BACK (-Z)",
            View::Right => "SIDE (+X)",
            View::Left => "LEFT (-X)",
            View::ThreeQuarter => "ISO (3/4)",
            View::Top => "TOP (+Y)",
            View::Bottom => "BOTTOM (-Y)",
        }
    }

    /// Camera basis (right, up, back = towards the camera), world space.
    fn basis(self) -> ([f32; 3], [f32; 3], [f32; 3]) {
        // Fixed constants (no trig at runtime): identical on every platform.
        const S: f32 = std::f32::consts::FRAC_1_SQRT_2;
        // three-quarter: azimuth 45 deg (between +Z and +X), elevation 30 deg.
        const CE: f32 = 0.866_025_4;
        const SE: f32 = 0.5;
        match self {
            View::Front => ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
            View::Back => ([-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]),
            View::Right => ([0.0, 0.0, -1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]),
            View::Left => ([0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]),
            View::Top => ([1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]),
            View::Bottom => ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0]),
            View::ThreeQuarter => {
                let back = [S * CE, SE, S * CE];
                let right = [S, 0.0, -S];
                // up = back x right
                let up = [
                    back[1] * right[2] - back[2] * right[1],
                    back[2] * right[0] - back[0] * right[2],
                    back[0] * right[1] - back[1] * right[0],
                ];
                (right, up, back)
            }
        }
    }
}

pub fn parse_views(s: &str) -> CliResult<Vec<View>> {
    let v: Vec<View> = s
        .split(',')
        .filter(|x| !x.trim().is_empty())
        .map(View::parse)
        .collect::<CliResult<_>>()?;
    if v.is_empty() {
        return Err(
            CliError::usage("--views is empty").hint("e.g. --views front,side,three-quarter,top")
        );
    }
    if v.len() > 16 {
        return Err(CliError::usage("at most 16 views").hint("pick fewer views"));
    }
    Ok(v)
}

/// Which normals the preview shades with: the same choices as
/// `export_glb`'s `normals`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shading {
    /// One normal per face (faceted).
    Flat,
    /// Smooth across every edge.
    Smooth,
    /// Hard edges where faces meet at more than this many degrees.
    Auto(f32),
    /// Normals stored on the mesh (unedited import), else smooth.
    Keep,
}

pub const SHADING_NAMES: &[&str] = &["auto", "flat", "smooth", "keep"];

impl Shading {
    pub fn name(self) -> &'static str {
        match self {
            Shading::Flat => "flat",
            Shading::Smooth => "smooth",
            Shading::Auto(_) => "auto",
            Shading::Keep => "keep",
        }
    }

    pub fn angle_deg(self) -> Option<f32> {
        match self {
            Shading::Auto(a) => Some(a),
            _ => None,
        }
    }

    /// What a plain `{"op":"export_glb"}` writes, read from the core's
    /// schema (an older core without `normals` exports smooth normals).
    pub fn export_default() -> Shading {
        let Some(spec) = schema::op_spec("export_glb") else {
            return Shading::Smooth;
        };
        let default_of = |name: &str| {
            spec.fields
                .iter()
                .find(|f| f.name == name)
                .and_then(|f| f.default)
                .and_then(|d| serde_json::from_str::<serde_json::Value>(d).ok())
        };
        let angle = default_of("angle_deg")
            .and_then(|v| v.as_f64())
            .unwrap_or(30.0) as f32;
        match default_of("normals").as_ref().and_then(|v| v.as_str()) {
            Some("auto") => Shading::Auto(angle),
            Some("flat") => Shading::Flat,
            Some("keep") => Shading::Keep,
            _ => Shading::Smooth,
        }
    }

    /// `--shading NAME [--angle-deg N]`; `None` = the export default.
    pub fn parse(name: Option<&str>, angle: Option<f32>) -> CliResult<Shading> {
        if let Some(a) = angle {
            if !a.is_finite() || !(0.0..=180.0).contains(&a) {
                return Err(CliError::usage(format!("--angle-deg {a} is out of range"))
                    .hint("use 0..=180 degrees (30 keeps boxes crisp and cylinders round)"));
            }
        }
        let s = match name {
            None => Shading::export_default(),
            Some(n) => match n.trim().to_ascii_lowercase().as_str() {
                "flat" => Shading::Flat,
                "smooth" => Shading::Smooth,
                "keep" => Shading::Keep,
                "auto" => Shading::Auto(30.0),
                other => {
                    let near = nearest(other, SHADING_NAMES.iter().copied(), 1);
                    let mut h = format!("valid: {}", SHADING_NAMES.join(", "));
                    if !near.is_empty() {
                        h = format!("did you mean '{}'? {h}", near[0]);
                    }
                    return Err(CliError::usage(format!("unknown shading '{other}'")).hint(h));
                }
            },
        };
        match (s, angle) {
            (Shading::Auto(_), Some(a)) => Ok(Shading::Auto(a)),
            (Shading::Auto(_), None) => Ok(Shading::Auto(
                Shading::export_default().angle_deg().unwrap_or(30.0),
            )),
            (_, Some(_)) => Err(
                CliError::usage("--angle-deg only applies to --shading auto")
                    .hint("drop --angle-deg, or pass --shading auto"),
            ),
            (s, None) => Ok(s),
        }
    }

    /// Unit normal per corner (half-edge slot), as the exporter computes it.
    fn corner_normals(self, m: &Mesh) -> Vec<[f32; 3]> {
        match self {
            Shading::Flat => corner_normals(m, NormalMode::Flat),
            Shading::Smooth => corner_normals(m, NormalMode::Smooth),
            Shading::Auto(a) => corner_normals(m, NormalMode::Auto { angle_deg: a }),
            Shading::Keep => {
                if let Some(c) = m.attr(AttrDomain::Corner, NORMAL).and_then(|a| a.as_vec3()) {
                    c.to_vec()
                } else if let Some(v) = m.attr(AttrDomain::Vertex, NORMAL).and_then(|a| a.as_vec3())
                {
                    let mut out = vec![[0.0; 3]; m.halfedge_slots()];
                    for h in m.halfedges() {
                        out[h.index()] =
                            v.get(m.from_vertex(h).index()).copied().unwrap_or([0.0; 3]);
                    }
                    out
                } else {
                    corner_normals(m, NormalMode::Smooth)
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct RenderOptions {
    /// Pixel size of each (square) view tile.
    pub size: u32,
    pub views: Vec<View>,
    pub wireframe: bool,
    pub highlight: bool,
    pub shading: Shading,
    /// Draw each object's own mesh (the cage) instead of its evaluated
    /// modifier stack.
    pub cage: bool,
    pub labels: bool,
    /// One row of views per object.
    pub per_object: bool,
    /// Fog along the view axis and outlines at depth jumps.
    pub depth_cue: bool,
    /// Colour faces by their material (false: every face the default grey).
    pub materials: bool,
}

impl RenderOptions {
    pub fn default_preview() -> Self {
        // The same defaults as `meshforge preview`.
        RenderOptions {
            size: 512,
            views: vec![View::Front, View::Right, View::Top, View::ThreeQuarter],
            wireframe: false,
            highlight: false,
            shading: Shading::export_default(),
            cage: false,
            labels: true,
            per_object: false,
            depth_cue: true,
            materials: true,
        }
    }
}

pub fn check_png_path(p: &str) -> CliResult<()> {
    if p.to_ascii_lowercase().ends_with(".png") {
        Ok(())
    } else {
        Err(CliError::usage(format!("'{p}': previews are PNG files"))
            .hint("use a .png extension, e.g. --out preview.png"))
    }
}

/// Geometry of one object ready to draw.
struct Item {
    pos: Vec<[f32; 3]>,
    /// Normal of each triangle corner (unused for flat shading).
    nrm: Vec<[[f32; 3]; 3]>,
    tris: Vec<[u32; 3]>,
    tri_sel: Vec<bool>,
    /// Display-space base colour of each triangle's material (`None`: the
    /// default grey).
    tri_color: Vec<Option<Rgb>>,
    edges: Vec<[u32; 2]>,
    sel_verts: Vec<u32>,
}

pub struct Png {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub triangles: usize,
    /// Back-facing triangles with real visible area after the depth test
    /// (silhouette specks left out, see `hatch_back_faces`), summed over
    /// the tiles (a triangle seen in two views counts twice).
    pub back_faces_visible: usize,
    /// Visible pixels of those triangles, summed over the tiles.
    pub back_face_pixels: usize,
    /// The same per tile, in sheet order.
    pub back_faces_by_tile: Vec<TileBackFaces>,
}

/// Visible back faces of one tile of the sheet.
pub struct TileBackFaces {
    pub view: View,
    /// The object, with `--per-object`.
    pub object: Option<String>,
    pub count: usize,
    pub pixels: usize,
}

impl Png {
    /// The `back_faces_visible`, `back_face_pixels` and `back_faces_by_view`
    /// reply fields, to merge into a reply object.
    pub fn back_faces_json(&self) -> serde_json::Map<String, serde_json::Value> {
        let per: Vec<serde_json::Value> = self
            .back_faces_by_tile
            .iter()
            .map(|t| {
                let mut v = serde_json::json!({"view": t.view.name(), "count": t.count, "pixels": t.pixels});
                if let Some(o) = &t.object {
                    v["object"] = serde_json::json!(o);
                }
                v
            })
            .collect();
        let mut m = serde_json::Map::new();
        m.insert("back_faces_visible".into(), self.back_faces_visible.into());
        m.insert("back_face_pixels".into(), self.back_face_pixels.into());
        m.insert("back_faces_by_view".into(), serde_json::Value::Array(per));
        m
    }
}

pub(crate) const BG: [u8; 3] = [52, 55, 61];
pub(crate) const BORDER: [u8; 3] = [30, 32, 36];
const WIRE: [u8; 3] = [22, 24, 28];
pub(crate) const LABEL: [u8; 3] = [205, 209, 216];
const BASE: Rgb = [0.78, 0.80, 0.84];
const SELECTED: Rgb = [1.0, 0.56, 0.18];
/// The back-face hatch: diagonal stripes of these two colours. No material
/// can look like this (materials are flat colours), so it reads on red too.
pub(crate) const HATCH_A: [u8; 3] = [255, 0, 255];
pub(crate) const HATCH_B: [u8; 3] = [24, 0, 24];
const VERT_SEL: [u8; 3] = [255, 196, 40];
const OUTLINE: [u8; 3] = [16, 17, 20];

/// Linear to sRGB (display) for one channel.
fn srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn items(session: &Session, names: &[String], opts: &RenderOptions) -> CliResult<Vec<Item>> {
    let mut out = Vec::new();
    for n in names {
        let Some(o) = session.object(n) else {
            let avail: Vec<&str> = session.objects().iter().map(|o| o.name.as_str()).collect();
            return Err(CliError::usage(format!("no object named '{n}'"))
                .hint(format!("objects in the file: {}", avail.join(", "))));
        };
        // What export writes: the modifier stack evaluated (unless --cage).
        // Selection ids name cage elements, so they are only highlighted
        // when the drawn mesh is the cage.
        let evaluated;
        let on_cage = opts.cage || o.modifiers.is_empty();
        let m: &Mesh = if on_cage {
            &o.mesh
        } else {
            evaluated = o.evaluated();
            &evaluated
        };
        let pos: Vec<[f32; 3]> = m.positions().to_vec();
        let ht = m.triangulate();
        let tris: Vec<[u32; 3]> = ht
            .iter()
            .map(|t| t.map(|h| m.from_vertex(h).raw()))
            .collect();
        let tri_faces: Vec<u32> = ht
            .iter()
            .map(|t| m.face(t[0]).map_or(u32::MAX, |f| f.raw()))
            .collect();
        let nrm: Vec<[[f32; 3]; 3]> = if opts.shading == Shading::Flat {
            Vec::new()
        } else {
            let cn = opts.shading.corner_normals(m);
            ht.iter()
                .map(|t| t.map(|h| cn.get(h.index()).copied().unwrap_or([0.0; 3])))
                .collect()
        };
        // Material base colours (linear in the session) as display albedo.
        let palette: Vec<Rgb> = session
            .materials()
            .iter()
            .map(|mi| [srgb(mi.color[0]), srgb(mi.color[1]), srgb(mi.color[2])])
            .collect();
        let tri_color: Vec<Option<Rgb>> =
            match m.attr(AttrDomain::Face, MATERIAL).and_then(|a| a.as_i32()) {
                Some(layer) if opts.materials => tri_faces
                    .iter()
                    .map(|&f| {
                        let k = *layer.get(f as usize)?;
                        palette.get(usize::try_from(k).ok()?).copied()
                    })
                    .collect(),
                _ => vec![None; tris.len()],
            };
        let (mut tri_sel, mut sel_verts) = (vec![false; tris.len()], Vec::new());
        if opts.highlight && on_cage {
            match o.selection.domain {
                Domain::Faces => {
                    let mut set = vec![false; m.face_slots()];
                    for &f in &o.selection.ids {
                        if let Some(s) = set.get_mut(f as usize) {
                            *s = true;
                        }
                    }
                    for (t, &f) in tri_sel.iter_mut().zip(&tri_faces) {
                        *t = set.get(f as usize).copied().unwrap_or(false);
                    }
                }
                Domain::Vertices => sel_verts = o.selection.ids.clone(),
            }
        }
        let mut edges = Vec::new();
        if opts.wireframe {
            for e in m.edges() {
                let (a, b) = m.edge_vertices(e);
                edges.push([a.raw(), b.raw()]);
            }
        }
        out.push(Item {
            pos,
            nrm,
            tris,
            tri_sel,
            tri_color,
            edges,
            sel_verts,
        });
    }
    Ok(out)
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn norm(a: [f32; 3]) -> [f32; 3] {
    let l = dot(a, a).sqrt();
    if l > 0.0 && l.is_finite() {
        [a[0] / l, a[1] / l, a[2] / l]
    } else {
        [0.0, 0.0, 0.0]
    }
}

/// Renders one tile. Returns it and its visible back faces.
fn render_view(
    items: &[&Item],
    view: View,
    label: &str,
    opts: &RenderOptions,
) -> (Canvas, BackStats) {
    let size = opts.size as usize;
    let mut cv = Canvas::new(size, size, BG).with_ids();
    // Per triangle id of this tile (items in order): is it back-facing?
    let mut back: Vec<bool> = Vec::new();
    let (r, u, bk) = view.basis();
    // Frame: extents of every vertex used by a triangle or an edge.
    let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
    for &it in items {
        let mut used = vec![false; it.pos.len()];
        for t in &it.tris {
            for &i in t {
                used[i as usize] = true;
            }
        }
        for (p, _) in it.pos.iter().zip(&used).filter(|(_, &u)| u) {
            let q = [dot(*p, r), dot(*p, u), dot(*p, bk)];
            for k in 0..3 {
                lo[k] = lo[k].min(q[k]);
                hi[k] = hi[k].max(q[k]);
            }
        }
    }
    if !lo[0].is_finite() {
        return (cv, BackStats::default());
    }
    let ext = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(1e-6);
    let margin = 0.09;
    let s = size as f32 * (1.0 - 2.0 * margin) / ext;
    let (cx, cy) = ((lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5);
    let half = size as f32 * 0.5;
    let project = |p: [f32; 3]| Sv {
        x: (dot(p, r) - cx) * s + half,
        y: half - (dot(p, u) - cy) * s,
        z: dot(p, bk),
    };
    let bias = (hi[2] - lo[2]).max(ext) * 0.004;
    // Back faces are nudged this much towards the camera, so one lying on
    // a front face (an inward extrusion's walls on the old sides) wins the
    // tie cleanly instead of z-fighting; far below any real wall thickness.
    let back_bias = (hi[2] - lo[2]).max(ext) * 2e-4;

    let l1 = norm([
        -0.45 * r[0] + 0.65 * u[0] + 0.62 * bk[0],
        -0.45 * r[1] + 0.65 * u[1] + 0.62 * bk[1],
        -0.45 * r[2] + 0.65 * u[2] + 0.62 * bk[2],
    ]);
    let l2 = norm([
        0.6 * r[0] - 0.3 * u[0] + 0.5 * bk[0],
        0.6 * r[1] - 0.3 * u[1] + 0.5 * bk[1],
        0.6 * r[2] - 0.3 * u[2] + 0.5 * bk[2],
    ]);
    let light = |n: [f32; 3], albedo: Rgb| -> Rgb {
        let d1 = dot(n, l1).max(0.0);
        let d2 = dot(n, l2).max(0.0);
        let f = 1.0 - dot(n, bk).max(0.0);
        let rim = f * f * f * 0.30;
        let i = 0.22 + 0.68 * d1 + 0.18 * d2;
        [
            albedo[0] * i + rim,
            albedo[1] * i + rim,
            albedo[2] * i + rim,
        ]
    };

    for &it in items {
        let sv: Vec<Sv> = it.pos.iter().map(|&p| project(p)).collect();
        for (ti, t) in it.tris.iter().enumerate() {
            let [a, b, c] = t.map(|i| i as usize);
            let (pa, pb, pc) = (it.pos[a], it.pos[b], it.pos[c]);
            let e1 = [pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]];
            let e2 = [pc[0] - pa[0], pc[1] - pa[1], pc[2] - pa[2]];
            let gn = norm([
                e1[1] * e2[2] - e1[2] * e2[1],
                e1[2] * e2[0] - e1[0] * e2[2],
                e1[0] * e2[1] - e1[1] * e2[0],
            ]);
            let front = dot(gn, bk) >= 0.0;
            let sign = if front { 1.0 } else { -1.0 };
            let id = back.len() as u32;
            back.push(!front);
            let tri_sv = if front {
                [sv[a], sv[b], sv[c]]
            } else {
                [sv[a], sv[b], sv[c]].map(|p| Sv {
                    z: p.z + back_bias,
                    ..p
                })
            };
            // Back faces are shaded like front ones here and hatched after
            // the depth test (see `hatch_back_faces`).
            let albedo = if it.tri_sel[ti] {
                SELECTED
            } else {
                it.tri_color[ti].unwrap_or(BASE)
            };
            if opts.shading != Shading::Flat {
                let [na, nb, nc] = it.nrm[ti];
                cv.triangle_id(tri_sv, id, |w0, w1, w2| {
                    let n = norm([
                        (na[0] * w0 + nb[0] * w1 + nc[0] * w2) * sign,
                        (na[1] * w0 + nb[1] * w1 + nc[1] * w2) * sign,
                        (na[2] * w0 + nb[2] * w1 + nc[2] * w2) * sign,
                    ]);
                    light(n, albedo)
                });
            } else {
                let col = light([gn[0] * sign, gn[1] * sign, gn[2] * sign], albedo);
                cv.triangle_id(tri_sv, id, |_, _, _| col);
            }
        }
    }
    if opts.depth_cue {
        fog(&mut cv, ext);
    }
    let back_visible = hatch_back_faces(&mut cv, &back);
    if opts.depth_cue {
        outlines(&mut cv, ext);
    }
    for &it in items {
        let sv: Vec<Sv> = it.pos.iter().map(|&p| project(p)).collect();
        for e in &it.edges {
            let (a, b) = (e[0] as usize, e[1] as usize);
            if a < sv.len() && b < sv.len() {
                cv.line(sv[a], sv[b], bias, WIRE);
            }
        }
        let rad = (size / 160).max(1) as i64;
        for &v in &it.sel_verts {
            if let Some(&p) = sv.get(v as usize) {
                cv.dot(p, rad, bias, VERT_SEL);
            }
        }
    }

    // World-axis gizmo, bottom-left: X red, Y green, Z blue.
    let len = (size as f32 / 14.0).max(8.0);
    let o = Sv {
        x: len + 8.0,
        y: size as f32 - len - 8.0,
        z: 0.0,
    };
    let axes: [([f32; 3], [u8; 3]); 3] = [
        ([1.0, 0.0, 0.0], [230, 80, 80]),
        ([0.0, 1.0, 0.0], [110, 210, 110]),
        ([0.0, 0.0, 1.0], [100, 150, 255]),
    ];
    let mut order: Vec<usize> = (0..3).collect();
    order.sort_by(|&i, &j| dot(axes[i].0, bk).total_cmp(&dot(axes[j].0, bk)));
    for i in order {
        let (ax, col) = axes[i];
        let end = Sv {
            x: o.x + dot(ax, r) * len,
            y: o.y - dot(ax, u) * len,
            z: 0.0,
        };
        cv.line(o, end, f32::INFINITY, col);
        cv.line(
            Sv { x: o.x + 1.0, ..o },
            Sv {
                x: end.x + 1.0,
                ..end
            },
            f32::INFINITY,
            col,
        );
    }
    if opts.labels {
        let scale = if size >= 384 { 2 } else { 1 };
        cv.text(6 * scale, 6 * scale, scale, label, LABEL);
    }
    (cv, back_visible)
}

/// Back faces seen in one tile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct BackStats {
    /// Back-facing triangles with real visible area (see
    /// [`hatch_back_faces`]).
    pub count: usize,
    /// Visible pixels of those triangles.
    pub pixels: usize,
    /// Back-facing triangles with any visible pixel, specks included (the
    /// count before the threshold; kept for the tests' table).
    #[cfg_attr(not(test), allow(dead_code))]
    pub any_tris: usize,
    /// Every visible back-face pixel, specks included.
    #[cfg_attr(not(test), allow(dead_code))]
    pub any_pixels: usize,
}

/// Least number of interior pixels (see [`hatch_back_faces`]) a back-facing
/// triangle needs in a tile of `size` pixels to count: 4 at the default
/// 512, scaled with the tile's area, at least 1.
fn back_face_min_pixels(size: usize) -> usize {
    ((4 * size * size) as f64 / (512.0 * 512.0))
        .round()
        .max(1.0) as usize
}

/// Paints every pixel won by a back-facing triangle with the diagonal
/// hatch (stripes about 1/64 of the tile wide, at least 3 px) and counts
/// the back-facing triangles with real visible area.
///
/// A pixel is interior when its 8 neighbours are back-face pixels too. A
/// closed, consistently wound mesh shows back faces only as specks along
/// silhouettes (a nearly edge-on triangle just behind the rim winning a
/// pixel or a 1-2 px sliver): those have no interior pixels at any tile
/// size, while flipped walls and open geometry seen from inside fill
/// areas. A triangle counts when it owns at least
/// [`back_face_min_pixels`] interior pixels.
fn hatch_back_faces(cv: &mut Canvas, back: &[bool]) -> BackStats {
    let stripe = (cv.w / 64).max(3);
    let (w, h) = (cv.w, cv.h);
    let is_back = |id: u32| id != NO_ID && back.get(id as usize).copied().unwrap_or(false);
    let mut px = vec![0usize; back.len()];
    let mut interior = vec![0usize; back.len()];
    for y in 0..h {
        for x in 0..w {
            let id = cv.id[y * w + x];
            if !is_back(id) {
                continue;
            }
            px[id as usize] += 1;
            if x > 0
                && y > 0
                && x + 1 < w
                && y + 1 < h
                && (y - 1..=y + 1).all(|yy| (x - 1..=x + 1).all(|xx| is_back(cv.id[yy * w + xx])))
            {
                interior[id as usize] += 1;
            }
        }
    }
    for y in 0..h {
        for x in 0..w {
            if !is_back(cv.id[y * w + x]) {
                continue;
            }
            let c = if ((x + y) / stripe) % 2 == 0 {
                HATCH_A
            } else {
                HATCH_B
            };
            cv.put(x, y, c);
        }
    }
    let min = back_face_min_pixels(w.max(h));
    let mut st = BackStats::default();
    for (&n, &i) in px.iter().zip(&interior) {
        if n > 0 {
            st.any_tris += 1;
            st.any_pixels += n;
        }
        if i >= min {
            st.count += 1;
            st.pixels += n;
        }
    }
    st
}

/// Depth cue, part 1, on the shaded triangles of a tile: fog towards the
/// background along the view axis (the nearest surface keeps its colour,
/// the farthest is darkened by 45%). The back-face hatch is drawn after it,
/// so it keeps its exact colours. A depth range under 0.1% of the framed
/// extent `ext` (one flat face towards the camera) gets no fog, so float
/// noise in z does not speckle it.
fn fog(cv: &mut Canvas, ext: f32) {
    let (w, h) = (cv.w, cv.h);
    let (mut zmin, mut zmax) = (f32::INFINITY, f32::NEG_INFINITY);
    for &z in cv.z.iter().filter(|z| z.is_finite()) {
        zmin = zmin.min(z);
        zmax = zmax.max(z);
    }
    if !zmin.is_finite() {
        return;
    }
    let range = (zmax - zmin).max(ext * 1e-3).max(1e-12);
    let bg = BG.map(|c| c as f32);
    for i in 0..w * h {
        let z = cv.z[i];
        if !z.is_finite() {
            continue;
        }
        let far = (zmax - z) / range;
        let k = 0.45 * far;
        for (px, b) in cv.rgb[i * 3..i * 3 + 3].iter_mut().zip(bg) {
            let v = *px as f32;
            *px = (v + (b * 0.6 - v) * k).round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// Depth cue, part 2: a dark outline on the far side of every depth jump
/// larger than 1.5% of the framed extent `ext` (silhouettes, and the edge
/// of a part standing on another). Wireframe and labels are drawn after
/// it, untouched.
fn outlines(cv: &mut Canvas, ext: f32) {
    let (w, h) = (cv.w, cv.h);
    let jump = 0.015 * ext;
    let mut mark = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let z = cv.z[i];
            for (dx, dy) in [(1usize, 0usize), (0, 1)] {
                let (nx, ny) = (x + dx, y + dy);
                if nx >= w || ny >= h {
                    continue;
                }
                let j = ny * w + nx;
                let zn = cv.z[j];
                if !z.is_finite() && !zn.is_finite() {
                    continue;
                }
                let d = if z.is_finite() && zn.is_finite() {
                    (z - zn).abs()
                } else {
                    f32::INFINITY
                };
                if d > jump {
                    mark[if z < zn { i } else { j }] = true;
                }
            }
        }
    }
    for (i, &m) in mark.iter().enumerate() {
        if m {
            cv.rgb[i * 3..i * 3 + 3].copy_from_slice(&OUTLINE);
        }
    }
}

/// Renders `names` (objects of `session`) into a PNG.
pub fn render_session(session: &Session, names: &[String], opts: &RenderOptions) -> CliResult<Png> {
    if !(16..=4096).contains(&opts.size) {
        return Err(
            CliError::usage(format!("--size {} is out of range", opts.size))
                .hint("use a tile size between 16 and 4096 pixels"),
        );
    }
    let items = items(session, names, opts)?;
    let triangles: usize = items.iter().map(|i| i.tris.len()).sum();
    if triangles == 0 {
        return Err(CliError::command("empty", "nothing to render: the objects have no faces")
            .hint("check the file with 'meshforge info'; render-preview draws faces, not points or lines"));
    }
    // Tiles: (objects drawn, view, label).
    let mut tiles: Vec<(Vec<&Item>, View, String)> = Vec::new();
    let cols = if opts.per_object {
        for (it, name) in items.iter().zip(names) {
            for &v in &opts.views {
                tiles.push((
                    vec![it],
                    v,
                    format!("{} {}", name.to_ascii_uppercase(), v.label()),
                ));
            }
        }
        opts.views.len()
    } else {
        let all: Vec<&Item> = items.iter().collect();
        for &v in &opts.views {
            tiles.push((all.clone(), v, v.label().to_string()));
        }
        match opts.views.len() {
            1 => 1,
            2 | 4 => 2,
            3 | 5 | 6 | 9 => 3,
            n => (n as f32).sqrt().ceil() as usize,
        }
    };
    let rows = tiles.len().div_ceil(cols);
    let size = opts.size as usize;
    let (w, h) = (cols * size, rows * size);
    if w * h > 64 << 20 {
        return Err(
            CliError::usage(format!("the sheet would be {w}x{h} pixels"))
                .hint("use a smaller --size, fewer --views, or --object to pick objects"),
        );
    }
    let mut img = Canvas::new(w, h, BG);
    let mut back_faces_by_tile = Vec::with_capacity(tiles.len());
    for (k, (its, v, label)) in tiles.iter().enumerate() {
        let (tile, back) = render_view(its, *v, label, opts);
        back_faces_by_tile.push(TileBackFaces {
            view: *v,
            object: opts.per_object.then(|| names[k / cols].clone()),
            count: back.count,
            pixels: back.pixels,
        });
        let (ox, oy) = ((k % cols) * size, (k / cols) * size);
        for y in 0..size {
            let src = &tile.rgb[y * size * 3..(y + 1) * size * 3];
            let d = ((oy + y) * w + ox) * 3;
            img.rgb[d..d + size * 3].copy_from_slice(src);
        }
    }
    for c in 1..cols {
        for y in 0..h {
            img.put(c * size, y, BORDER);
        }
    }
    for rr in 1..rows {
        for x in 0..w {
            img.put(x, rr * size, BORDER);
        }
    }
    Ok(Png {
        bytes: png::encode_rgb(w as u32, h as u32, &img.rgb),
        width: w as u32,
        height: h as u32,
        triangles,
        back_faces_visible: back_faces_by_tile.iter().map(|t| t.count).sum(),
        back_face_pixels: back_faces_by_tile.iter().map(|t| t.pixels).sum(),
        back_faces_by_tile,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn session(cmds: serde_json::Value) -> Session {
        let mut s = Session::new();
        let r: serde_json::Value = serde_json::from_str(&s.apply_json(&cmds.to_string())).unwrap();
        assert_eq!(r["ok"], true, "{r}");
        s
    }

    fn tile(s: &Session, view: View, cue: bool) -> Canvas {
        let mut opts = RenderOptions::default_preview();
        opts.size = 128;
        opts.labels = false;
        opts.depth_cue = cue;
        let names: Vec<String> = s.objects().iter().map(|o| o.name.clone()).collect();
        let its = items(s, &names, &opts).unwrap();
        let refs: Vec<&Item> = its.iter().collect();
        render_view(&refs, view, "", &opts).0
    }

    fn px(cv: &Canvas, x: usize, y: usize) -> [u8; 3] {
        let i = (y * cv.w + x) * 3;
        [cv.rgb[i], cv.rgb[i + 1], cv.rgb[i + 2]]
    }

    #[test]
    fn red_cube_previews_red() {
        let s = session(json!([
            {"op":"create_primitive","kind":"cube","name":"crate"},
            {"op":"set_material","object":"crate","name":"paint","color":[0.8,0.05,0.05]}
        ]));
        for view in [View::Front, View::Top, View::ThreeQuarter] {
            let cv = tile(&s, view, true);
            let [r, g, b] = px(&cv, 64, 64);
            assert!(
                r > 70 && r as u32 > 2 * g as u32 && r as u32 > 2 * b as u32,
                "{view:?}: {r},{g},{b}"
            );
        }
        // Unmaterialed faces stay grey.
        let grey = session(json!({"op":"create_primitive","kind":"cube","name":"crate"}));
        let [r, g, b] = px(&tile(&grey, View::Front, true), 64, 64);
        assert!(
            r.abs_diff(g) < 16 && g.abs_diff(b) < 16 && r > 80,
            "{r},{g},{b}"
        );
    }

    /// Pixels of the back-face hatch's bright stripe.
    fn hatch_px(cv: &Canvas) -> usize {
        cv.rgb.chunks_exact(3).filter(|p| *p == HATCH_A).count()
    }

    #[test]
    fn back_faces_are_hatched_and_counted_on_any_material() {
        // An inward extrusion of a red box's top: its walls lie on the old
        // sides, facing in. Red would hide a red tint; the hatch shows.
        let bad = session(json!([
            {"op":"create_primitive","kind":"cube","name":"kart"},
            {"op":"set_material","object":"kart","name":"paint","color":[0.8,0.05,0.05]},
            {"op":"select","object":"kart","select":{"faces_facing":[0,1,0]}},
            {"op":"extrude","object":"kart","distance":-0.4}
        ]));
        let clean = session(json!([
            {"op":"create_primitive","kind":"cube","name":"kart"},
            {"op":"set_material","object":"kart","name":"paint","color":[0.8,0.05,0.05]}
        ]));
        let mut opts = RenderOptions::default_preview();
        opts.size = 128;
        let names = vec!["kart".to_string()];
        let png = render_session(&bad, &names, &opts).unwrap();
        assert!(png.back_faces_visible > 0);
        let by: Vec<usize> = png.back_faces_by_tile.iter().map(|t| t.count).collect();
        // front, side, iso see the walls; top sees them edge-on.
        assert!(by[0] > 0 && by[1] > 0 && by[3] > 0, "{by:?}");
        assert_eq!(by[2], 0, "{by:?}");
        assert_eq!(by.iter().sum::<usize>(), png.back_faces_visible);
        for view in [View::Front, View::ThreeQuarter] {
            let n = hatch_px(&tile(&bad, view, true));
            assert!(n > 200, "{view:?}: {n} hatch pixels");
        }
        // Not z-fighting: the upper band of the front view is hatch (one
        // of the stripe colours), not red.
        let cv = tile(&bad, View::Front, true);
        let [r, g, b] = px(&cv, 64, 20);
        assert!([r, g, b] == HATCH_A || [r, g, b] == HATCH_B, "{r},{g},{b}");
        // The clean box: no hatch, count 0.
        let png = render_session(&clean, &names, &opts).unwrap();
        assert_eq!(png.back_faces_visible, 0);
        for view in [View::Front, View::Top, View::ThreeQuarter] {
            assert_eq!(hatch_px(&tile(&clean, view, true)), 0, "{view:?}");
        }
    }

    #[test]
    fn no_materials_draws_grey_and_flat_faces_stay_even() {
        let s = session(json!([
            {"op":"create_primitive","kind":"cube","name":"crate"},
            {"op":"set_material","object":"crate","name":"paint","color":[0.8,0.05,0.05]}
        ]));
        let mut opts = RenderOptions::default_preview();
        opts.size = 128;
        opts.labels = false;
        opts.materials = false;
        let its = items(&s, &["crate".to_string()], &opts).unwrap();
        let refs: Vec<&Item> = its.iter().collect();
        let (cv, back) = render_view(&refs, View::Front, "", &opts);
        assert_eq!(back.count, 0);
        let [r, g, b] = px(&cv, 64, 64);
        assert!(r.abs_diff(g) < 16 && g.abs_diff(b) < 16, "{r},{g},{b}");
        // One face towards the camera: the fog leaves it one even colour
        // (no speckle from float noise in its depth).
        let face: Vec<[u8; 3]> = (20..108)
            .flat_map(|y| (20..108).map(move |x| (x, y)))
            .map(|(x, y)| px(&cv, x, y))
            .collect();
        assert!(face.iter().all(|p| *p == face[0]), "speckled face");
    }

    #[test]
    fn per_face_materials_colour_their_faces() {
        // A green top on a brown crate: the top view is green, the front brown.
        let s = session(json!([
            {"op":"create_primitive","kind":"cube","name":"crate"},
            {"op":"set_material","object":"crate","name":"wood","color":[0.4,0.2,0.05]},
            {"op":"select","object":"crate","select":{"faces_facing":[0,1,0]}},
            {"op":"set_material","object":"crate","name":"moss","color":[0.05,0.6,0.05],"target":"selection"}
        ]));
        let [r, g, b] = px(&tile(&s, View::Top, true), 64, 64);
        assert!(g > r && g > b, "top {r},{g},{b}");
        let [r, g, b] = px(&tile(&s, View::Front, true), 64, 64);
        assert!(r > g && g > b, "front {r},{g},{b}");
    }

    #[test]
    fn top_view_depth_cue_separates_stacked_parts() {
        // A small block standing on a wide slab, same material: seen from
        // above both tops face the camera and shade alike, so only the depth
        // cue tells them apart.
        let s = session(json!([
            {"op":"create_primitive","kind":"cube","name":"slab","size":2},
            {"op":"transform","object":"slab","target":"object","scale":[1,0.2,1]},
            {"op":"create_primitive","kind":"cube","name":"block","size":0.6,"center":[0,0.5,0]}
        ]));
        let plain = tile(&s, View::Top, false);
        let cued = tile(&s, View::Top, true);
        let lum = |p: [u8; 3]| p.iter().map(|&c| c as u32).sum::<u32>();
        // Without the cue the two tops are the same colour ...
        assert!(lum(px(&plain, 64, 64)).abs_diff(lum(px(&plain, 64, 20))) < 6);
        // ... with it the lower slab is clearly darker than the block on top.
        let (top, low) = (lum(px(&cued, 64, 64)), lum(px(&cued, 64, 20)));
        assert!(top > low + 60, "block {top} vs slab {low}");
        // And the block's outline is drawn on the slab around it.
        let row: Vec<u32> = (0..128).map(|x| lum(px(&cued, x, 64))).collect();
        let dark = lum(OUTLINE) + 3;
        assert!(
            row[30..64].iter().any(|&l| l <= dark),
            "no outline left of the block: {row:?}"
        );
    }

    fn props() -> Vec<(&'static str, serde_json::Value)> {
        vec![
            (
                "box",
                json!([{"op":"create_primitive","kind":"cube","name":"a"}]),
            ),
            (
                "sphere",
                json!([{"op":"create_primitive","kind":"uv_sphere","name":"a"}]),
            ),
            (
                "cylinder",
                json!([{"op":"create_primitive","kind":"cylinder","name":"a"}]),
            ),
            (
                "torus",
                json!([{"op":"create_primitive","kind":"torus","name":"a"}]),
            ),
            (
                "tree",
                json!([
                    {"op":"create_primitive","kind":"cylinder","name":"trunk","radius":0.15,"height":1,"segments":12,"center":[0,0.5,0]},
                    {"op":"create_primitive","kind":"cone","name":"leaves","radius":0.6,"height":1.4,"segments":12,"center":[0,1.6,0]}
                ]),
            ),
            (
                "kart",
                json!([
                    {"op":"create_primitive","kind":"cube","name":"body","size":1,"center":[0,0.45,0]},
                    {"op":"transform","object":"body","target":"object","scale":[1.2,0.4,2]},
                    {"op":"create_primitive","kind":"cube","name":"seat","size":0.5,"center":[0,0.8,-0.2]},
                    {"op":"create_primitive","kind":"cylinder","name":"w1","radius":0.25,"height":0.2,"segments":16,"center":[0.7,0.25,0.7]},
                    {"op":"transform","object":"w1","target":"object","rotate_deg":[0,0,90],"pivot":"centroid"},
                    {"op":"create_primitive","kind":"cylinder","name":"w2","radius":0.25,"height":0.2,"segments":16,"center":[-0.7,0.25,0.7]},
                    {"op":"transform","object":"w2","target":"object","rotate_deg":[0,0,90],"pivot":"centroid"},
                    {"op":"create_primitive","kind":"cylinder","name":"w3","radius":0.25,"height":0.2,"segments":16,"center":[0.7,0.25,-0.7]},
                    {"op":"transform","object":"w3","target":"object","rotate_deg":[0,0,90],"pivot":"centroid"},
                    {"op":"create_primitive","kind":"cylinder","name":"w4","radius":0.25,"height":0.2,"segments":16,"center":[-0.7,0.25,-0.7]},
                    {"op":"transform","object":"w4","target":"object","rotate_deg":[0,0,90],"pivot":"centroid"}
                ]),
            ),
            (
                "bevelled box",
                json!([
                    {"op":"create_primitive","kind":"cube","name":"a"},
                    {"op":"add_modifier","object":"a","modifier":{"type":"bevel","width":0.1,"segments":3,"angle_deg":30}}
                ]),
            ),
            (
                "radial fence",
                json!([
                    {"op":"create_primitive","kind":"cube","name":"post","size":0.2,"center":[2,0.5,0]},
                    {"op":"transform","object":"post","target":"object","scale":[1,5,1],"pivot":"centroid"},
                    {"op":"array","object":"post","count":12,"axis":"y","angle_deg":360,"center":[0,0,0]}
                ]),
            ),
            (
                "solid bowl",
                json!([
                    {"op":"create_primitive","kind":"uv_sphere","name":"bowl","segments":24,"rings":12},
                    {"op":"select","object":"bowl","select":{"in_box":{"min":[-2,0.01,-2],"max":[2,2,2]}}},
                    {"op":"delete_faces","object":"bowl"},
                    {"op":"solidify","object":"bowl","thickness":0.08}
                ]),
            ),
            (
                "open bowl",
                json!([
                    {"op":"create_primitive","kind":"uv_sphere","name":"bowl","segments":24,"rings":12},
                    {"op":"select","object":"bowl","select":{"in_box":{"min":[-2,0.01,-2],"max":[2,2,2]}}},
                    {"op":"delete_faces","object":"bowl"}
                ]),
            ),
            (
                "bad kart",
                json!([
                    {"op":"create_primitive","kind":"cube","name":"kart"},
                    {"op":"select","object":"kart","select":{"faces_facing":[0,1,0]}},
                    {"op":"extrude","object":"kart","distance":-0.4}
                ]),
            ),
        ]
    }

    /// The back-face count on clean closed props is 0 at every tile size
    /// (the old any-pixel count read silhouette specks: `any` below), and
    /// clearly non-zero on an inward extrusion and on open geometry seen
    /// from inside. Run with --nocapture for the table.
    #[test]
    fn back_face_count_ignores_silhouette_specks() {
        for size in [128u32, 256, 512, 1024] {
            for (name, cmds) in props() {
                let s = session(cmds);
                let mut opts = RenderOptions::default_preview();
                opts.size = size;
                let names: Vec<String> = s.objects().iter().map(|o| o.name.clone()).collect();
                let png = render_session(&s, &names, &opts).unwrap();
                let its = items(&s, &names, &opts).unwrap();
                let refs: Vec<&Item> = its.iter().collect();
                let (mut any_t, mut any_p) = (0, 0);
                for &v in &opts.views {
                    let (_, b) = render_view(&refs, v, "", &opts);
                    any_t += b.any_tris;
                    any_p += b.any_pixels;
                }
                println!(
                    "{size:5} {name:13} any {any_t:4} tris {any_p:7} px -> count {:4} pixels {:7}",
                    png.back_faces_visible, png.back_face_pixels
                );
                match name {
                    // Its outward skin, seen from inside from above.
                    "open bowl" => assert!(
                        png.back_faces_visible >= 50
                            && png.back_face_pixels > 5000 * (size as usize / 128).pow(2),
                        "{size} {name}: {} / {}",
                        png.back_faces_visible,
                        png.back_face_pixels
                    ),
                    "bad kart" => assert!(
                        png.back_faces_visible >= 8
                            && png.back_face_pixels > 10000 * (size as usize / 128).pow(2),
                        "{size} {name}: {} / {}",
                        png.back_faces_visible,
                        png.back_face_pixels
                    ),
                    _ => assert_eq!(
                        (png.back_faces_visible, png.back_face_pixels),
                        (0, 0),
                        "{size} {name} (any-pixel count {any_t})"
                    ),
                }
            }
        }
        assert_eq!(back_face_min_pixels(512), 4);
        assert_eq!(back_face_min_pixels(128), 1);
        assert_eq!(back_face_min_pixels(1024), 16);
    }
}
