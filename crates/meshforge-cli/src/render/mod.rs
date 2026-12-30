//! `render-preview`: a CPU software rasteriser so an agent can look at a mesh.
//!
//! Orthographic views framed on the geometry, z-buffer, Lambert shading with
//! the same normals the GLB export writes (flat, smooth, auto by angle, or
//! keep) and the faces' materials: base colours, base colour textures and
//! vertex colours (unmaterialed faces grey); beauty adds the normal,
//! roughness/metallic, occlusion and emissive maps (`material`);
//! with a fill light and a rim light, a depth cue (fog along the view axis
//! and dark outlines where the depth jumps, so stacked parts read apart in
//! top views), optional wireframe of the
//! polygon edges, selection highlight, visible back faces drawn as a
//! magenta/black diagonal hatch (a pattern no material colour can produce,
//! so flipped normals and open geometry seen from inside stand out on any
//! material, and are counted), a small world-axis gizmo and a label per view. Views are
//! tiled into one PNG. Single-threaded and free of randomness, so the same
//! input gives the same bytes.

mod font;
pub mod material;
pub mod png;
mod raster;
mod rig;
mod hair_preview;
pub mod strands;
pub mod uv;

use crate::apidoc::nearest;
use crate::error::{api_error, CliError, CliResult};
use meshforge::attr::{AttrDomain, MATERIAL, NORMAL};
use meshforge::command::{schema, Domain, Session};
use meshforge::ops::{shaded_corner_normals as corner_normals, NormalMode};
use meshforge::Mesh;
use material::{Corners, Materials, Point, Tri};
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
    /// Each object's own shading, exactly as the default export writes it:
    /// its custom normals, flat faces and sharp edges, or auto smooth at
    /// this angle for an object without shading state.
    Object(f32),
}

pub const SHADING_NAMES: &[&str] = &["object", "auto", "flat", "smooth", "keep"];

impl Shading {
    pub fn name(self) -> &'static str {
        match self {
            Shading::Flat => "flat",
            Shading::Smooth => "smooth",
            Shading::Auto(_) => "auto",
            Shading::Keep => "keep",
            Shading::Object(_) => "object",
        }
    }

    pub fn angle_deg(self) -> Option<f32> {
        match self {
            Shading::Auto(a) | Shading::Object(a) => Some(a),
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
            Some("object") => Shading::Object(angle),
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
                "object" => Shading::Object(30.0),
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
            (Shading::Object(_), Some(a)) => Ok(Shading::Object(a)),
            (Shading::Object(_), None) => Ok(Shading::Object(
                Shading::export_default().angle_deg().unwrap_or(30.0),
            )),
            (_, Some(_)) => Err(
                CliError::usage("--angle-deg only applies to --shading auto or object")
                    .hint("drop --angle-deg, or pass --shading auto"),
            ),
            (s, None) => Ok(s),
        }
    }

    /// Unit normal per corner (half-edge slot), as the exporter computes it
    /// (sharp edges and flat faces of a shaded mesh stay hard).
    fn corner_normals(self, m: &Mesh) -> Vec<[f32; 3]> {
        match self {
            Shading::Flat => corner_normals(m, NormalMode::Flat),
            Shading::Smooth => corner_normals(m, NormalMode::Smooth),
            Shading::Auto(a) => corner_normals(m, NormalMode::Auto { angle_deg: a }),
            // The exporter's `object` normals (`ExportNormals::Object`).
            Shading::Object(a) => {
                if meshforge::ops::has_shading(m) {
                    meshforge::ops::effective_normals(m)
                } else {
                    corner_normals(m, NormalMode::Auto { angle_deg: a })
                }
            }
            Shading::Keep => match stored_normals(m) {
                Stored::Usable(n) => n,
                // Broken file normals (NaN or zero length) would shade
                // black or not at all: recompute as a plain export does.
                Stored::Broken => corner_normals(
                    m,
                    NormalMode::Auto {
                        angle_deg: Shading::export_default().angle_deg().unwrap_or(30.0),
                    },
                ),
                Stored::None => corner_normals(m, NormalMode::Smooth),
            },
        }
    }
}

/// Normals stored on a mesh (an unedited import's), per corner.
enum Stored {
    Usable(Vec<[f32; 3]>),
    /// Some live corner's normal is NaN, infinite or (almost) zero length.
    Broken,
    None,
}

fn stored_normals(m: &Mesh) -> Stored {
    let out = if let Some(c) = m.attr(AttrDomain::Corner, NORMAL).and_then(|a| a.as_vec3()) {
        c.to_vec()
    } else if let Some(v) = m.attr(AttrDomain::Vertex, NORMAL).and_then(|a| a.as_vec3()) {
        let mut out = vec![[0.0; 3]; m.halfedge_slots()];
        for h in m.halfedges() {
            out[h.index()] = v.get(m.from_vertex(h).index()).copied().unwrap_or([0.0; 3]);
        }
        out
    } else {
        return Stored::None;
    };
    let ok = |n: &[f32; 3]| n.iter().all(|x| x.is_finite()) && dot(*n, *n) > 1e-12;
    let live_ok = m
        .halfedges()
        .filter(|&h| m.face(h).is_some())
        .all(|h| out.get(h.index()).is_some_and(ok));
    if live_ok {
        Stored::Usable(out)
    } else {
        Stored::Broken
    }
}

/// True if every object in `names` stores usable normals (corner or
/// vertex; none NaN or zero length), as an unedited import with normals
/// does.
pub fn all_have_normals(session: &Session, names: &[String]) -> bool {
    !names.is_empty()
        && names.iter().all(|n| {
            session.object(n).is_some_and(|o| {
                // A shared mesh's copies have normals when it has.
                o.modifiers.is_empty() && matches!(stored_normals(o.stored_mesh()), Stored::Usable(_))
            })
        })
}

/// What the sheet is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// For checking a model (the default): back faces hatched magenta and
    /// counted, depth cue, view-relative lighting.
    Debug,
    /// For showing a model: back faces in their material colour (lit as
    /// seen), key + fill + hemisphere light, 2x2 supersampled, no depth cue.
    /// Back faces are still counted in the reply, not drawn (except those
    /// of see-through faces, alpha < 1: blended, not counted; debug counts
    /// them).
    Beauty,
}

pub const STYLE_NAMES: &[&str] = &["debug", "beauty"];

impl Style {
    pub fn name(self) -> &'static str {
        match self {
            Style::Debug => "debug",
            Style::Beauty => "beauty",
        }
    }

    pub fn parse(s: &str) -> CliResult<Style> {
        match s.trim().to_ascii_lowercase().as_str() {
            "debug" => Ok(Style::Debug),
            "beauty" => Ok(Style::Beauty),
            other => {
                let near = nearest(other, STYLE_NAMES.iter().copied(), 1);
                let mut h = "valid: debug (the default: back faces hatched, depth cue) or beauty (presentation)"
                    .to_string();
                if !near.is_empty() {
                    h = format!("did you mean '{}'? {h}", near[0]);
                }
                Err(CliError::usage(format!("unknown style '{other}'")).hint(h))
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
    /// Debug (hatch, depth cue) or beauty (presentation). Beauty never
    /// draws the depth cue, whatever `depth_cue` says.
    pub style: Style,
    /// Overlay each skinned object's skeleton (in its pose): joints as dots,
    /// bones as lines, drawn over the mesh.
    pub skeleton: bool,
    /// Colour skinned objects' faces by this joint's weight (blue 0 to red 1).
    pub weights: Option<String>,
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
            style: Style::Debug,
            skeleton: false,
            weights: None,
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
    /// Each triangle's session material (`None`: none, or not drawn).
    tri_mat: Vec<Option<u32>>,
    /// UVs and vertex colours the materials need.
    corners: Corners,
    /// Per triangle, the triangle across the edge opposite each corner
    /// (`u32::MAX`: a boundary or non-manifold edge).
    nbr: Vec<[u32; 3]>,
    edges: Vec<[u32; 2]>,
    sel_verts: Vec<u32>,
    /// `--skeleton`: bones and joints drawn over the mesh.
    rig: rig::Overlay,
    /// A hair object's strands (its mesh is empty).
    hair: Option<hair_preview::HairItem>,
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
    /// Textures that could not be drawn, and why.
    pub warnings: Vec<String>,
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

/// Marks the session materials the faces of `m` use.
fn mark_materials(m: &Mesh, used: &mut [bool]) {
    if let Some(l) = m.attr(AttrDomain::Face, MATERIAL).and_then(|a| a.as_i32()) {
        for f in m.faces() {
            if let Some(u) = l
                .get(f.index())
                .and_then(|&k| usize::try_from(k).ok())
                .and_then(|k| used.get_mut(k))
            {
                *u = true;
            }
        }
    }
}

fn items(
    session: &Session,
    names: &[String],
    opts: &RenderOptions,
) -> CliResult<(Vec<Item>, Materials)> {
    let drawn: Vec<&meshforge::command::SessionObject> =
        names.iter().filter_map(|n| session.object(n)).collect();
    if let Some(j) = &opts.weights {
        rig::check_weights_joint(session, &drawn, j)?;
    }
    let all: Vec<&str> = names.iter().map(String::as_str).collect();
    session.check_copies("preview", &all).map_err(api_error)?;
    // Very large grooms preview as an even subset of their strands.
    let hair_stride = hair_preview::preview_stride(drawn.iter().filter_map(|o| o.hair.as_ref()).map(|h| &h.curves));
    // A weight map shows weights only.
    let textured = opts.materials && opts.weights.is_none();
    let mut used = vec![false; session.materials().len()];
    if textured {
        for o in &drawn {
            if opts.cage || o.modifiers.is_empty() {
                mark_materials(o.stored_mesh(), &mut used);
            } else {
                mark_materials(&o.evaluated(), &mut used);
            }
        }
    }
    let mut mats = Materials::build(session, &used, opts.style == Style::Beauty);
    let mut out = Vec::new();
    for n in names {
        let Some(o) = session.object(n) else {
            let avail: Vec<&str> = session.objects().iter().map(|o| o.name.as_str()).collect();
            return Err(CliError::usage(format!("no object named '{n}'"))
                .hint(format!("objects in the file: {}", avail.join(", "))));
        };
        if let Some(h) = &o.hair {
            out.push(Item {
                pos: Vec::new(),
                nrm: Vec::new(),
                tris: Vec::new(),
                tri_sel: Vec::new(),
                tri_color: Vec::new(),
                tri_mat: Vec::new(),
                corners: Corners::default(),
                nbr: Vec::new(),
                edges: Vec::new(),
                sel_verts: Vec::new(),
                rig: rig::Overlay::default(),
                hair: Some(hair_preview::HairItem::from_curves(&h.curves, hair_stride)),
            });
            continue;
        }
        // What export writes: the modifier stack evaluated (unless --cage),
        // in the object's pose (`pose`). Selection ids name cage elements,
        // so they are only highlighted when the drawn mesh is the cage.
        let (evaluated, cage);
        let on_cage = opts.cage || (o.modifiers.is_empty() && o.pose().is_none());
        let m: &Mesh = if on_cage {
            cage = o.world_mesh("preview", u64::MAX).map_err(api_error)?;
            &cage
        } else {
            evaluated = session.display_mesh(n).unwrap_or_else(|| o.evaluated());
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
        let tri_mat: Vec<Option<u32>> =
            match m.attr(AttrDomain::Face, MATERIAL).and_then(|a| a.as_i32()) {
                Some(layer) if opts.materials => tri_faces
                    .iter()
                    .map(|&f| {
                        layer
                            .get(f as usize)
                            .and_then(|&k| u32::try_from(k).ok())
                            .filter(|&k| (k as usize) < palette.len())
                    })
                    .collect(),
                _ => vec![None; tris.len()],
            };
        let tri_color: Vec<Option<Rgb>> = tri_mat
            .iter()
            .map(|k| k.map(|k| palette[k as usize]))
            .collect();
        let corners = if textured {
            Corners::new(m, n, &ht, &tri_mat, &mut mats)
        } else {
            Corners::default()
        };
        let tri_color = match &opts.weights {
            Some(j) => rig::weight_colors(session, o, m, &tris, j).unwrap_or(tri_color),
            None => tri_color,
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
        let nbr = tri_neighbours(&tris);
        let rig = if opts.skeleton {
            rig::object_overlay(session, o)
        } else {
            rig::Overlay::default()
        };
        out.push(Item {
            pos,
            nrm,
            tris,
            tri_sel,
            tri_color,
            tri_mat,
            corners,
            nbr,
            edges,
            sel_verts,
            rig,
            hair: None,
        });
    }
    // Skeletons no drawn object is bound to ride on the first item.
    if opts.skeleton {
        let extra = rig::unbound_overlay(session, &drawn);
        if let Some(first) = out.first_mut() {
            first.rig.bones.extend(extra.bones);
            first.rig.joints.extend(extra.joints);
        }
    }
    Ok((out, mats))
}

/// For each triangle, the triangle sharing the edge opposite each corner
/// (`u32::MAX` when the edge has no single partner).
fn tri_neighbours(tris: &[[u32; 3]]) -> Vec<[u32; 3]> {
    let mut by_edge: std::collections::HashMap<(u32, u32), (u32, u8, u32)> =
        std::collections::HashMap::with_capacity(tris.len() * 2);
    for (t, tri) in tris.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (tri[(k + 1) % 3], tri[(k + 2) % 3]);
            let key = (a.min(b), a.max(b));
            let e = by_edge.entry(key).or_insert((t as u32, k as u8, 0));
            e.2 += 1;
        }
    }
    let mut out = vec![[u32::MAX; 3]; tris.len()];
    for (t, tri) in tris.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (tri[(k + 1) % 3], tri[(k + 2) % 3]);
            let &(first, _, n) = &by_edge[&(a.min(b), a.max(b))];
            if n != 2 {
                continue;
            }
            if first as usize != t {
                out[t][k] = first;
                // The first triangle's slot for this edge.
                let fk = by_edge[&(a.min(b), a.max(b))].1 as usize;
                out[first as usize][fk] = t as u32;
            }
        }
    }
    out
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

/// The material of triangle `ti`, if its pixels need one.
fn surface_of<'a>(
    mats: &'a Materials,
    it: &'a Item,
    ti: usize,
    sv: [Sv; 3],
) -> Option<Tri<'a>> {
    let pos = it.tris[ti].map(|i| it.pos[i as usize]);
    mats.triangle(it.tri_mat[ti], &it.corners, ti, &sv, pos)
}

/// Renders one tile. Returns it and its visible back faces.
fn render_view(
    items: &[&Item],
    mats: &Materials,
    view: View,
    label: &str,
    opts: &RenderOptions,
) -> (Canvas, BackStats) {
    let size = opts.size as usize;
    let beauty = opts.style == Style::Beauty;
    // Beauty draws the geometry at 2x2 and averages it down (anti-aliasing).
    let ss: usize = if beauty { 2 } else { 1 };
    let mut cv = Canvas::new(size * ss, size * ss, BG).with_ids();
    // Per triangle id of this tile (items in order): is it back-facing, and
    // its screen-space depth gradient (dz/dx, dz/dy per pixel), which tells
    // a depth jump from a steep but continuous surface (see `outlines`).
    let mut back: Vec<bool> = Vec::new();
    let mut grads: Vec<[f32; 2]> = Vec::new();
    // The item and triangle of each id.
    let mut drawn: Vec<(u32, u32)> = Vec::new();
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
        let hair_pts = it.hair.as_ref().map_or(&[][..], |h| &h.pos[..]);
        for p in it.pos.iter().zip(&used).filter(|(_, &u)| u).map(|(p, _)| p).chain(hair_pts) {
            let q = [dot(*p, r), dot(*p, u), dot(*p, bk)];
            for k in 0..3 {
                lo[k] = lo[k].min(q[k]);
                hi[k] = hi[k].max(q[k]);
            }
        }
    }
    if !lo[0].is_finite() {
        return (Canvas::new(size, size, BG), BackStats::default());
    }
    let ext = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(1e-6);
    let margin = 0.09;
    let s = size as f32 * (1.0 - 2.0 * margin) / ext;
    let (cx, cy) = ((lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5);
    let half = size as f32 * 0.5;
    // `k`: pixels per output pixel (1, or `ss` for the geometry pass).
    let project = |p: [f32; 3], k: f32| Sv {
        x: ((dot(p, r) - cx) * s + half) * k,
        y: (half - (dot(p, u) - cy) * s) * k,
        z: dot(p, bk),
    };
    let bias = (hi[2] - lo[2]).max(ext) * 0.004;
    // Back faces are nudged this much towards the camera, so one lying on
    // a front face (an inward extrusion's walls on the old sides) wins the
    // tie cleanly instead of z-fighting; far below any real wall thickness.
    // Near a silhouette edge (a back face meeting a front face of the same
    // surface) the nudge fades and turns into a push away: on the edge the
    // two tie exactly, and the front face must win there, or every pixel
    // whose centre falls on the edge shows as a back-face speck.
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
    // The surroundings a polished metal mirrors (beauty): ground, horizon,
    // sky, blurred with roughness.
    let mirror = |d: [f32; 3], rough: f32| -> f32 {
        let t = (d[1] / (0.25 + rough) * 0.5 + 0.5).clamp(0.0, 1.0);
        0.22 + 0.68 * t * t * (3.0 - 2.0 * t)
    };
    // Beauty, a point of a material: diffuse light on the non-metal share,
    // mirrored surroundings on the metal one, a highlight from the key.
    let lit = |n: [f32; 3], p: &Point| -> Rgb {
        let facing = dot(n, bk).max(0.0);
        let ambient = (0.42 + 0.08 * n[1]) * p.occlusion;
        let i = ambient + 0.45 * dot(n, l1).max(0.0) + 0.20 * facing;
        let f = 1.0 - facing;
        let rim = f * f * f * 0.12 * p.occlusion;
        let k = 2.0 * dot(n, bk);
        let env = mirror(
            [k * n[0] - bk[0], k * n[1] - bk[1], k * n[2] - bk[2]],
            p.roughness,
        ) * p.occlusion;
        let metal = env + (i - env) * p.roughness * p.roughness;
        let a = (p.roughness * p.roughness).max(0.02);
        let e = 2.0 / (a * a) - 2.0;
        let h = norm([l1[0] + bk[0], l1[1] + bk[1], l1[2] + bk[2]]);
        let shine =
            ((e + 2.0) * 0.125 * dot(n, h).max(0.0).powf(e) * dot(n, l1).max(0.0)).min(8.0) * 0.45;
        std::array::from_fn(|c| {
            let f0 = 0.04 + (p.albedo[c] - 0.04) * p.metallic;
            p.albedo[c] * (i + (metal - i) * p.metallic) + shine * f0 + rim + p.emissive[c]
        })
    };
    let light = |n: [f32; 3], albedo: Rgb| -> Rgb {
        let f = 1.0 - dot(n, bk).max(0.0);
        if beauty {
            // Hemisphere ambient (sky above, ground below) + a key from the
            // upper left + a fill from the camera + a faint rim. A face
            // turned towards the camera gets at least ~0.34 of its albedo,
            // so no outward face reads black, however it is tilted.
            let i = 0.42 + 0.08 * n[1] + 0.45 * dot(n, l1).max(0.0) + 0.20 * dot(n, bk).max(0.0);
            let rim = f * f * f * 0.12;
            return [
                albedo[0] * i + rim,
                albedo[1] * i + rim,
                albedo[2] * i + rim,
            ];
        }
        let d1 = dot(n, l1).max(0.0);
        let d2 = dot(n, l2).max(0.0);
        let rim = f * f * f * 0.30;
        let i = 0.22 + 0.68 * d1 + 0.18 * d2;
        [
            albedo[0] * i + rim,
            albedo[1] * i + rim,
            albedo[2] * i + rim,
        ]
    };

    // Shading normal of a point, on the front side.
    let normal_at = |it: &Item, ti: usize, gn: [f32; 3], w: [f32; 3]| -> [f32; 3] {
        match it.nrm.get(ti) {
            Some([a, b, c]) => norm(std::array::from_fn(|k| {
                a[k] * w[0] + b[k] * w[1] + c[k] * w[2]
            })),
            None => gn,
        }
    };

    // Geometric normal of a triangle, and whether it faces the camera.
    let facing = |it: &Item, ti: usize| -> ([f32; 3], bool) {
        let [pa, pb, pc] = it.tris[ti].map(|i| it.pos[i as usize]);
        let e1 = [pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]];
        let e2 = [pc[0] - pa[0], pc[1] - pa[1], pc[2] - pa[2]];
        let gn = norm([
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ]);
        (gn, dot(gn, bk) >= 0.0)
    };

    // First which triangle is seen at each pixel; its colour later, once.
    //
    // Beauty: see-through triangles (alpha < 1, blended) are drawn after
    // every opaque one, back to front, blended over what is behind them
    // (no depth or id written, so they hide nothing and back faces behind
    // glass still count). The debug style draws them opaque, so flipped
    // or open glass is hatched and counted like any other face.
    let mut see_through: Vec<(f32, usize, usize)> = Vec::new();
    for (ii, &it) in items.iter().enumerate() {
        let sv: Vec<Sv> = it.pos.iter().map(|&p| project(p, ss as f32)).collect();
        // Every triangle's facing first: a back face's silhouette edges are
        // those shared with a front face.
        let geo: Vec<([f32; 3], bool)> = (0..it.tris.len()).map(|ti| facing(it, ti)).collect();
        for (ti, t) in it.tris.iter().enumerate() {
            let [a, b, c] = t.map(|i| i as usize);
            let tri_sv = [sv[a], sv[b], sv[c]];
            let surface = surface_of(mats, it, ti, tri_sv);
            if beauty && surface.as_ref().is_some_and(|s| s.see_through) {
                // Sort key: the centroid's depth (larger z = nearer).
                see_through.push(((sv[a].z + sv[b].z + sv[c].z) / 3.0, ii, ti));
                continue;
            }
            let (gn, front) = geo[ti];
            let id = back.len() as u32;
            // The back of a double-sided material (a leaf card) is meant to
            // be seen.
            back.push(!front && !surface.as_ref().is_some_and(Tri::double_sided));
            if opts.depth_cue && !beauty {
                grads.push(depth_gradient(tri_sv));
            }
            drawn.push((ii as u32, ti as u32));
            // Back faces: per corner k, 1 / (distance in pixels from corner
            // k to the opposite edge) when that edge is a silhouette edge
            // (0: not one), so `w_k / h_k` is a pixel's distance to it.
            let mut sil = [0.0f32; 3];
            if !front {
                let area2 = ((tri_sv[1].x - tri_sv[0].x) * (tri_sv[2].y - tri_sv[0].y)
                    - (tri_sv[1].y - tri_sv[0].y) * (tri_sv[2].x - tri_sv[0].x))
                    .abs();
                for k in 0..3 {
                    let n = it.nbr[ti][k];
                    // A neighbour folded flat onto this face (an inward
                    // extrusion's wall lying on the old side: opposite
                    // normals) is no silhouette: the two coincide over the
                    // whole face, and the back face must win there, right
                    // up to the edge, or a shallow flip would hide.
                    if n != u32::MAX
                        && geo[n as usize].1
                        && dot(gn, geo[n as usize].0) > -0.999
                        && area2 > 0.0
                    {
                        let (p, q) = (tri_sv[(k + 1) % 3], tri_sv[(k + 2) % 3]);
                        let len = ((q.x - p.x).powi(2) + (q.y - p.y).powi(2)).sqrt();
                        // Distance of the pixel = w_k * area2 / len (in
                        // output pixels: divide by ss).
                        sil[k] = area2 / len.max(1e-12) / ss as f32;
                    }
                }
            }
            let zoff = |w0: f32, w1: f32, w2: f32| -> f32 {
                if front {
                    return 0.0;
                }
                // -1 on a silhouette edge, +1 from one pixel away on.
                let mut ramp = 1.0f32;
                for (k, w) in [w0, w1, w2].into_iter().enumerate() {
                    if sil[k] > 0.0 {
                        ramp = ramp.min((2.0 * w * sil[k] - 1.0).clamp(-1.0, 1.0));
                    }
                }
                back_bias * ramp
            };
            // Only the material knows where a cut-out has holes.
            match surface.filter(|s| !it.tri_sel[ti] && s.cuts(!beauty)) {
                Some(s) => {
                    cv.triangle_cut(tri_sv, id, zoff, |w0, w1, w2| s.at([w0, w1, w2], !beauty).map(|_| [0.0; 3]))
                }
                None => cv.triangle_zoff(tri_sv, id, zoff, |_, _, _| [0.0; 3]),
            }
        }
    }
    let mut seen = vec![false; drawn.len()];
    for &id in cv.id.iter().filter(|&&id| id != NO_ID) {
        seen[id as usize] = true;
    }
    for (id, &(ii, ti)) in drawn.iter().enumerate().filter(|x| seen[x.0]) {
        let (it, ti, id) = (items[ii as usize], ti as usize, id as u32);
        let tri_sv = it.tris[ti].map(|i| project(it.pos[i as usize], ss as f32));
        // Back faces are shaded like front ones here (lit from the side
        // the camera sees) and, in the debug style, hatched afterwards
        // (see `hatch_back_faces`).
        let (gn, front) = facing(it, ti);
        let sign = if front { 1.0 } else { -1.0 };
        let albedo = if it.tri_sel[ti] {
            SELECTED
        } else {
            it.tri_color[ti].unwrap_or(BASE)
        };
        let surface = surface_of(mats, it, ti, tri_sv);
        let surface = surface.filter(|s| !it.tri_sel[ti] && (beauty || s.varies()));
        if let Some(s) = surface {
            cv.paint(tri_sv, id, |w0, w1, w2| {
                let w = [w0, w1, w2];
                let Some(p) = s.at(w, !beauty) else {
                    unreachable!("a pixel that is cut out has no id");
                };
                let n = normal_at(it, ti, gn, w);
                if beauty {
                    lit(s.bend(n, w).map(|x| x * sign), &p)
                } else {
                    light(n.map(|x| x * sign), p.albedo)
                }
            });
        } else if opts.shading != Shading::Flat {
            let [na, nb, nc] = it.nrm[ti];
            cv.paint(tri_sv, id, |w0, w1, w2| {
                let n = norm([
                    (na[0] * w0 + nb[0] * w1 + nc[0] * w2) * sign,
                    (na[1] * w0 + nb[1] * w1 + nc[1] * w2) * sign,
                    (na[2] * w0 + nb[2] * w1 + nc[2] * w2) * sign,
                ]);
                light(n, albedo)
            });
        } else {
            let col = light([gn[0] * sign, gn[1] * sign, gn[2] * sign], albedo);
            cv.paint(tri_sv, id, |_, _, _| col);
        }
    }
    // Farthest first; ties in drawing order, so the bytes are stable.
    see_through.sort_by(|x, y| x.0.total_cmp(&y.0).then((x.1, x.2).cmp(&(y.1, y.2))));
    let mut svs: Vec<Option<Vec<Sv>>> = vec![None; items.len()];
    for &(_, ii, ti) in &see_through {
        let it = items[ii];
        let sv =
            svs[ii].get_or_insert_with(|| it.pos.iter().map(|&p| project(p, ss as f32)).collect());
        let [a, b, c] = it.tris[ti].map(|i| i as usize);
        let tri_sv = [sv[a], sv[b], sv[c]];
        let (gn, front) = facing(it, ti);
        let sign = if front { 1.0 } else { -1.0 };
        let Some(s) = surface_of(mats, it, ti, tri_sv) else {
            continue;
        };
        cv.triangle_blend(tri_sv, back_bias, |w0, w1, w2| {
            let w = [w0, w1, w2];
            let p = s.at(w, false)?;
            let n = normal_at(it, ti, gn, w);
            Some(if it.tri_sel[ti] {
                (light(n.map(|x| x * sign), SELECTED), p.alpha)
            } else {
                (lit(s.bend(n, w).map(|x| x * sign), &p), p.alpha)
            })
        });
    }
    let back_visible = if beauty {
        // Counted as in the debug style (on the 2x canvas: the threshold
        // scales with its area, pixels are given in output pixels).
        let st = hatch_back_faces(&mut cv, &back, false);
        cv = downsample(&cv, ss);
        let q = |n: usize| (n + ss * ss / 2) / (ss * ss);
        BackStats {
            pixels: q(st.pixels),
            any_pixels: q(st.any_pixels),
            ..st
        }
    } else {
        if opts.depth_cue {
            fog(&mut cv, ext);
        }
        let st = hatch_back_faces(&mut cv, &back, true);
        if opts.depth_cue {
            outlines(&mut cv, ext, &grads);
        }
        st
    };
    let hair: Vec<&hair_preview::HairItem> = items.iter().filter_map(|it| it.hair.as_ref()).collect();
    if !hair.is_empty() {
        let meshes: Vec<hair_preview::MeshRef> =
            items.iter().filter(|it| !it.tris.is_empty()).map(|it| (&it.pos[..], &it.tris[..])).collect();
        let frame = hair_preview::Frame { basis: (r, u, bk), center: [cx, cy], scale: s, z_front: hi[2], ext };
        hair_preview::overlay(&mut cv, &hair, &meshes, &frame);
    }
    for &it in items {
        let sv: Vec<Sv> = it.pos.iter().map(|&p| project(p, 1.0)).collect();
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
        if !it.rig.is_empty() {
            rig::draw(&mut cv, &it.rig, size, &|p| project(p, 1.0));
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

/// Screen-space depth gradient (dz/dx, dz/dy per pixel) of a triangle's
/// plane; zero for one under half a pixel of screen area (a sliver seen
/// edge-on, whose plane says nothing reliable and would blow up), so its
/// pixels fall back to the plain depth step.
fn depth_gradient([a, b, c]: [Sv; 3]) -> [f32; 2] {
    let area2 = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    if !area2.is_finite() || area2.abs() < 1.0 {
        return [0.0, 0.0];
    }
    let (dzb, dzc) = (b.z - a.z, c.z - a.z);
    [
        (dzb * (c.y - a.y) - dzc * (b.y - a.y)) / area2,
        (dzc * (b.x - a.x) - dzb * (c.x - a.x)) / area2,
    ]
}

/// Averages `k`x`k` blocks of `cv` into a canvas `k` times smaller (the
/// nearest depth of each block kept, for the wireframe's depth test).
fn downsample(cv: &Canvas, k: usize) -> Canvas {
    if k == 1 {
        return Canvas {
            w: cv.w,
            h: cv.h,
            rgb: cv.rgb.clone(),
            z: cv.z.clone(),
            id: Vec::new(),
        };
    }
    let (w, h) = (cv.w / k, cv.h / k);
    let mut out = Canvas::new(w, h, BG);
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0u32; 3];
            let mut z = f32::NEG_INFINITY;
            for dy in 0..k {
                for dx in 0..k {
                    let i = (y * k + dy) * cv.w + x * k + dx;
                    for (c, s) in sum.iter_mut().enumerate() {
                        *s += cv.rgb[i * 3 + c] as u32;
                    }
                    z = z.max(cv.z[i]);
                }
            }
            let n = (k * k) as u32;
            out.put(x, y, sum.map(|s| ((s + n / 2) / n) as u8));
            out.z[y * w + x] = z;
        }
    }
    out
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
/// [`back_face_min_pixels`] interior pixels. `paint: false` only counts
/// (the beauty style).
fn hatch_back_faces(cv: &mut Canvas, back: &[bool], paint: bool) -> BackStats {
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
    for y in (0..h).filter(|_| paint) {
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
///
/// A jump is measured against each pixel's own surface: the neighbour's
/// depth is compared with the depth the pixel's triangle plane predicts
/// there (`grads`: per triangle id, dz/dx and dz/dy per pixel), and the
/// smaller of the two ways round counts. A steep but continuous surface (a
/// roof slope or a seat seen at a grazing angle, where the depth changes a
/// lot from pixel to pixel) is therefore not outlined all over, which
/// painted such faces black.
fn outlines(cv: &mut Canvas, ext: f32, grads: &[[f32; 2]]) {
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
                    let g = |id: u32| {
                        grads
                            .get(id as usize)
                            .map_or(0.0, |g| g[0] * dx as f32 + g[1] * dy as f32)
                    };
                    let from_i = (zn - (z + g(cv.id[i]))).abs();
                    let from_j = (z - (zn - g(cv.id[j]))).abs();
                    from_i.min(from_j)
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
    let (items, mats) = items(session, names, opts)?;
    let triangles: usize = items.iter().map(|i| i.tris.len()).sum();
    if triangles == 0 && items.iter().all(|i| i.hair.is_none()) {
        return Err(CliError::command("empty", "nothing to render: the objects have no faces")
            .hint("check the file with 'meshforge info'; render-preview draws faces, not points, lines or curve objects (curve_to_mesh makes a mesh of one)"));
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
    let draw = |(its, v, label): &(Vec<&Item>, View, String)| render_view(its, &mats, *v, label, opts);
    // Tiles are independent, so threads change nothing but the time. A few
    // at a time, and one when they are large (a beauty tile is drawn at
    // 2x): the memory stays that of a few tiles.
    #[cfg(feature = "parallel")]
    let at_once = if size <= 1024 { 4 } else { 1 };
    #[cfg(not(feature = "parallel"))]
    let at_once = 1;
    for (c, some) in tiles.chunks(at_once).enumerate() {
        #[cfg(feature = "parallel")]
        let drawn: Vec<(Canvas, BackStats)> = {
            use rayon::prelude::*;
            some.par_iter().map(draw).collect()
        };
        #[cfg(not(feature = "parallel"))]
        let drawn: Vec<(Canvas, BackStats)> = some.iter().map(draw).collect();
        for (i, ((_, v, _), (tile, back))) in some.iter().zip(drawn).enumerate() {
            let k = c * at_once + i;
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
        warnings: mats.warnings,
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
        let (its, mats) = items(s, &names, &opts).unwrap();
        let refs: Vec<&Item> = its.iter().collect();
        render_view(&refs, &mats, view, "", &opts).0
    }

    fn px(cv: &Canvas, x: usize, y: usize) -> [u8; 3] {
        let i = (y * cv.w + x) * 3;
        [cv.rgb[i], cv.rgb[i + 1], cv.rgb[i + 2]]
    }

    #[test]
    fn hair_objects_draw_over_the_tile() {
        let s = session(json!([
            {"op":"create_primitive","kind":"uv_sphere","name":"ball","radius":0.5,"segments":24,"rings":12},
            {"op":"hair_generate","object":"ball","name":"fur","count":3000,"length":0.15,"points":6,"seed":3}
        ]));
        let bald = session(json!([
            {"op":"create_primitive","kind":"uv_sphere","name":"ball","radius":0.5,"segments":24,"rings":12}
        ]));
        let a = tile(&s, View::Front, false);
        let b = tile(&bald, View::Front, false);
        // Deterministic.
        assert_eq!(a.rgb, tile(&s, View::Front, false).rgb);
        // Hair around the silhouette: the furry tile differs from the bald
        // one along a row through the centre, outside the ball.
        let y = a.h / 2;
        let changed = (0..a.w).filter(|&x| px(&a, x, y) != px(&b, x, y)).count();
        assert!(changed > a.w / 8, "{changed}");
        // A hair object alone still renders (no faces needed).
        let mut opts = RenderOptions::default_preview();
        opts.size = 64;
        assert!(render_session(&s, &["fur".to_string()], &opts).is_ok());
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
        let (its, mats) = items(&s, &["crate".to_string()], &opts).unwrap();
        let refs: Vec<&Item> = its.iter().collect();
        let (cv, back) = render_view(&refs, &mats, View::Front, "", &opts);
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

    fn tile_with(s: &Session, view: View, size: u32, style: Style) -> (Canvas, BackStats) {
        let mut opts = RenderOptions::default_preview();
        opts.size = size;
        opts.labels = false;
        opts.style = style;
        opts.depth_cue = style == Style::Debug;
        let names: Vec<String> = s.objects().iter().map(|o| o.name.clone()).collect();
        let (its, mats) = items(s, &names, &opts).unwrap();
        let refs: Vec<&Item> = its.iter().collect();
        render_view(&refs, &mats, view, "", &opts)
    }

    /// Share of the drawn (non-background) pixels painted the outline colour.
    fn outline_share(cv: &Canvas) -> f64 {
        let drawn = cv.id.iter().filter(|&&i| i != NO_ID).count();
        let dark = cv
            .rgb
            .chunks_exact(3)
            .zip(&cv.id)
            .filter(|(p, &i)| i != NO_ID && *p == OUTLINE)
            .count();
        dark as f64 / drawn.max(1) as f64
    }

    #[test]
    fn steep_faces_are_not_outlined_black() {
        // A thin seat seen from the iso view at 128 px, and a roof slope
        // tilted 32.6 degrees (nearly edge-on from the iso camera) at 384:
        // the old outline test compared raw depth steps, and every pixel of
        // these steep but continuous faces was a "jump", painted black.
        let seat = session(json!([
            {"op":"create_primitive","kind":"cube","name":"seat","size":[1,0.06,1]},
            {"op":"set_material","object":"seat","name":"wood","color":[0.4,0.25,0.1]}
        ]));
        let (cv, _) = tile_with(&seat, View::ThreeQuarter, 128, Style::Debug);
        assert!(outline_share(&cv) < 0.25, "seat {}", outline_share(&cv));
        let roof = session(json!([
            {"op":"create_primitive","kind":"cube","name":"roof","size":[3.3,0.16,4.7],"center":[-1.41,3.41,0]},
            {"op":"transform","object":"roof","target":"object","rotate_deg":[0,0,32.6]},
            {"op":"set_material","object":"roof","name":"tiles","color":[0.55,0.12,0.08]}
        ]));
        let (cv, _) = tile_with(&roof, View::ThreeQuarter, 384, Style::Debug);
        assert!(outline_share(&cv) < 0.25, "roof {}", outline_share(&cv));
        // Its top face is lit: the tile's middle reads red, not black.
        let [r, g, b] = px(&cv, 192, 192);
        assert!(r > 90 && r as u32 > g as u32 + 30, "{r},{g},{b}");
        // A real depth jump still gets its outline (the block on the slab
        // in `top_view_depth_cue_separates_stacked_parts`).
    }

    #[test]
    fn closed_meshes_show_no_silhouette_specks() {
        // A thin wall slab and a small box touching it, in the views whose
        // axis-aligned edges land exactly on pixel centres (iso edges run
        // at slope 1/2): before, the back face won the exact tie on its
        // silhouette edge and every such pixel was a magenta speck.
        let s = session(json!([
            {"op":"create_primitive","kind":"cube","name":"a","size":[0.9,0.9,0.12]},
            {"op":"create_primitive","kind":"cube","name":"wall","size":[5,3,0.2],"center":[0,0,-0.1]},
            {"op":"create_primitive","kind":"cube","name":"shutter","size":[0.35,0.95,0.06],"center":[-0.7,0,0.03]}
        ]));
        let mut bad = Vec::new();
        for size in [128u32, 384, 512, 1024] {
            for view in [View::ThreeQuarter, View::Front, View::Right, View::Top] {
                let (cv, st) = tile_with(&s, view, size, Style::Debug);
                if (hatch_px(&cv), st.any_tris) != (0, 0) {
                    bad.push(format!(
                        "{size} {view:?}: {} hatch px, {} tris",
                        hatch_px(&cv),
                        st.any_tris
                    ));
                }
            }
        }
        assert!(bad.is_empty(), "{bad:?}");
    }

    #[test]
    fn debug_still_catches_small_real_flips() {
        // The silhouette fix must not hide real mistakes at a small tile:
        // a cube with one face wound the wrong way (its front), and a
        // shallow inward extrusion of a cube's top (walls about 3 px tall
        // at 128 px, lying on the old sides).
        let obj = "v -0.5 -0.5 -0.5\nv 0.5 -0.5 -0.5\nv 0.5 0.5 -0.5\nv -0.5 0.5 -0.5\n\
                   v -0.5 -0.5 0.5\nv 0.5 -0.5 0.5\nv 0.5 0.5 0.5\nv -0.5 0.5 0.5\n\
                   f 5 8 7 6\nf 1 4 3 2\nf 1 2 6 5\nf 4 8 7 3\nf 1 5 8 4\nf 2 3 7 6\n";
        let flipped = session(json!([
            {"op":"import_obj","name":"flip","data":crate::b64::encode(obj.as_bytes())}
        ]));
        let shallow = session(json!([
            {"op":"create_primitive","kind":"cube","name":"box"},
            {"op":"select","object":"box","select":{"faces_facing":[0,1,0]}},
            {"op":"extrude","object":"box","distance":-0.03}
        ]));
        for (name, s) in [("flipped face", &flipped), ("shallow extrusion", &shallow)] {
            let mut opts = RenderOptions::default_preview();
            opts.size = 128;
            let names: Vec<String> = s.objects().iter().map(|o| o.name.clone()).collect();
            let png = render_session(s, &names, &opts).unwrap();
            assert!(png.back_faces_visible > 0, "{name}: not counted");
            let (cv, _) = tile_with(s, View::Front, 128, Style::Debug);
            assert!(hatch_px(&cv) > 0, "{name}: no hatch in the front view");
        }
    }

    #[test]
    fn beauty_style_draws_no_hatch_but_counts_back_faces() {
        let bad = session(json!([
            {"op":"create_primitive","kind":"cube","name":"kart"},
            {"op":"set_material","object":"kart","name":"paint","color":[0.8,0.05,0.05]},
            {"op":"select","object":"kart","select":{"faces_facing":[0,1,0]}},
            {"op":"extrude","object":"kart","distance":-0.4}
        ]));
        let mut opts = RenderOptions::default_preview();
        opts.size = 128;
        opts.style = Style::Beauty;
        opts.depth_cue = false;
        let names = vec!["kart".to_string()];
        let beauty = render_session(&bad, &names, &opts).unwrap();
        opts.style = Style::Debug;
        opts.depth_cue = true;
        let debug = render_session(&bad, &names, &opts).unwrap();
        assert!(beauty.back_faces_visible > 0, "beauty still counts");
        // Counted on a 2x canvas: close to the debug count, not equal.
        let (b, d) = (
            beauty.back_face_pixels as f64,
            debug.back_face_pixels as f64,
        );
        assert!((b - d).abs() < 0.1 * d, "pixels beauty {b} vs debug {d}");
        let (cv, _) = tile_with(&bad, View::Front, 128, Style::Beauty);
        assert!(
            !cv.rgb.chunks_exact(3).any(|p| p == HATCH_A || p == HATCH_B),
            "hatch in beauty"
        );
        assert_eq!((cv.w, cv.h), (128, 128));
    }

    #[test]
    fn beauty_blends_see_through_materials() {
        // A red block behind a blue glass pane (alpha 0.3), seen from the
        // front: beauty shows the block through the glass; debug draws the
        // glass opaque (so flipped glass would still be hatched).
        let s = session(json!([
            {"op":"create_primitive","kind":"cube","name":"block","size":0.5},
            {"op":"set_material","object":"block","name":"paint","color":[0.8,0.05,0.05]},
            {"op":"create_primitive","kind":"cube","name":"pane","size":[1.2,1.2,0.05],"center":[0,0,0.6]},
            {"op":"set_material","object":"pane","name":"glass","color":[0.1,0.2,0.9,0.3]}
        ]));
        let (b, st) = tile_with(&s, View::Front, 64, Style::Beauty);
        let [r, g, bl] = px(&b, 32, 32);
        assert!(
            r > 90 && r > bl,
            "beauty: the block shows through: {r},{g},{bl}"
        );
        assert_eq!(st.count, 0, "the glass adds no back faces");
        // Outside the block, the glass tints the background.
        let edge = px(&b, 8, 32);
        assert_ne!(edge, BG, "the pane is drawn over the background");
        let (d, _) = tile_with(&s, View::Front, 64, Style::Debug);
        let [r, _, bl] = px(&d, 32, 32);
        assert!(bl > r, "debug: the glass is opaque: {r},{bl}");
        // Opaque materials draw exactly as before: no alpha, no change.
        let solid = session(json!([
            {"op":"create_primitive","kind":"cube","name":"block","size":0.5},
            {"op":"set_material","object":"block","name":"paint","color":[0.8,0.05,0.05,1.0]}
        ]));
        let plain = session(json!([
            {"op":"create_primitive","kind":"cube","name":"block","size":0.5},
            {"op":"set_material","object":"block","name":"paint","color":[0.8,0.05,0.05]}
        ]));
        assert_eq!(
            tile_with(&solid, View::ThreeQuarter, 64, Style::Beauty)
                .0
                .rgb,
            tile_with(&plain, View::ThreeQuarter, 64, Style::Beauty)
                .0
                .rgb
        );
        // Deterministic: the same bytes twice.
        assert_eq!(b.rgb, tile_with(&s, View::Front, 64, Style::Beauty).0.rgb);
    }

    #[test]
    fn beauty_lights_every_outward_face() {
        // Every side of a dark green box, from every view: a face turned
        // towards the camera keeps at least a third of its albedo.
        let s = session(json!([
            {"op":"create_primitive","kind":"cube","name":"shutter","size":[0.4,1,0.3]},
            {"op":"set_material","object":"shutter","name":"green","color":[0.12,0.35,0.15]}
        ]));
        let lum = |p: [u8; 3]| p.iter().map(|&c| c as u32).sum::<u32>();
        let albedo = lum([
            (srgb(0.12) * 255.0) as u8,
            (srgb(0.35) * 255.0) as u8,
            (srgb(0.15) * 255.0) as u8,
        ]);
        for view in [
            View::Front,
            View::Back,
            View::Right,
            View::Left,
            View::Top,
            View::Bottom,
            View::ThreeQuarter,
        ] {
            let (cv, _) = tile_with(&s, view, 64, Style::Beauty);
            // The middle of the tile is the box (no anti-aliased edge).
            let l = lum(px(&cv, 32, 32));
            assert!(3 * l >= albedo, "{view:?}: {l} vs albedo {albedo}");
        }
    }

    #[test]
    fn tri_neighbours_pairs_shared_edges() {
        // Two triangles sharing edge 1-2; edge 0 of each is the shared one.
        let n = tri_neighbours(&[[0, 1, 2], [3, 2, 1]]);
        assert_eq!(n, vec![[1, u32::MAX, u32::MAX], [0, u32::MAX, u32::MAX]]);
        // A third triangle on the same edge: non-manifold, no partner.
        let n = tri_neighbours(&[[0, 1, 2], [3, 2, 1], [4, 1, 2]]);
        assert_eq!(n[0][0], u32::MAX);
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
                let (its, mats) = items(&s, &names, &opts).unwrap();
                let refs: Vec<&Item> = its.iter().collect();
                let (mut any_t, mut any_p) = (0, 0);
                for &v in &opts.views {
                    let (_, b) = render_view(&refs, &mats, v, "", &opts);
                    any_t += b.any_tris;
                    any_p += b.any_pixels;
                }
                println!(
                    "{size:5} {name:13} any {any_t:4} tris {any_p:7} px -> count {:4} pixels {:7}",
                    png.back_faces_visible, png.back_face_pixels
                );
                if size <= 512 && png.back_faces_visible == 0 {
                    // The beauty style counts the same way (on its 2x canvas).
                    opts.style = Style::Beauty;
                    let b = render_session(&s, &names, &opts).unwrap();
                    assert_eq!(b.back_faces_visible, 0, "{size} {name} beauty");
                    opts.style = Style::Debug;
                }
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
