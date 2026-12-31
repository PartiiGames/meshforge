//! Wire types of the command API: [`Command`] (in), [`CommandResult`] and
//! [`CommandError`] (out). Everything here is plain serde data; the JSON
//! shape is documented for agents in `docs/command-api.md`.

use serde::{Deserialize, Serialize};
use std::fmt;

pub use super::bake_cmd::{BakeInfo, BakeNormalsArg, CurvatureModeArg, LightArg, LightmapInfo, NormalSpaceArg};
use super::constraint_types::{ConstraintArg, ConstraintsInfo};
pub use super::texture_cmd::{
    AlphaModeArg, FilterArg, GradientArg, GradientKind, ImageInfo, MinFilterArg, TextureMap,
    TextureSlot, WrapArg,
};

crate::wire::tagged_enum! {
tag = "op", remote = "Command", cfg(feature = "command");
/// One command. Serialized with an `"op"` tag in snake_case, e.g.
/// `{"op":"extrude","object":"a","distance":0.2}`. Unknown fields are
/// rejected so a misspelled argument is an error, not a silent default.
///
/// Fields named `faces` / `vertices` on edit commands are optional: when
/// omitted, the object's current selection (from the last `select`) is used.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    /// Adds a new object made from a primitive shape. Kind-specific
    /// parameters are optional and default as documented on [`PrimitiveKind`].
    CreatePrimitive {
        /// Shape.
        kind: PrimitiveKind,
        /// Object name. Default: the kind name, made unique (`cube`, `cube.1`, ...).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Cube edge length (default 1), or `[x, y, z]` for a box.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<ScaleArg>,
        /// Radius: sphere / cylinder / cone (default 0.5), torus ring (0.5),
        /// capsule (0.25).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        radius: Option<f32>,
        /// Torus tube radius (default 0.15; must be below `radius`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        minor_radius: Option<f32>,
        /// Cylinder / cone / capsule height (default 1; capsule: tip to tip).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<f32>,
        /// Segments around (default 16; torus 24).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        segments: Option<u32>,
        /// Rings: sphere pole to pole (default 8), torus around the tube (12),
        /// capsule per hemisphere (4).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rings: Option<u32>,
        /// Cylinder / cone caps (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        capped: Option<bool>,
        /// Grid quads along X (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        nx: Option<u32>,
        /// Grid quads along Y (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ny: Option<u32>,
        /// Grid extent along X (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size_x: Option<f32>,
        /// Grid extent along Y (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size_y: Option<f32>,
        /// Translation applied after construction (default origin).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        center: Option<[f32; 3]>,
        /// Ico sphere subdivisions 1..=10 (default 2; 1 is the icosahedron).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subdivisions: Option<u32>,
        /// Circle fill (default `ngon`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill: Option<CircleFill>,
    },
    /// Removes an object.
    DeleteObject {
        /// Object name.
        object: String,
    },
    /// Renames an object. Its geometry, selection, modifiers, materials,
    /// tags and skin stay as they are.
    RenameObject {
        /// Current name.
        object: String,
        /// New name (must not be empty or taken by another object).
        name: String,
    },
    /// Hides an object from export (`export_glb`, `export_stl`) or shows it
    /// again, like Blender's per-object render visibility. A hidden object
    /// stays in the session: it is still a boolean operand, its modifier
    /// stack still evaluates, and `query` reports it.
    SetVisibility {
        /// Object name.
        object: String,
        /// True hides the object from export; false shows it again.
        hidden: bool,
    },
    /// Extrudes faces along their normals (region extrude).
    Extrude {
        /// Object name.
        object: String,
        /// Face ids; default: current face selection.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Distance along the normal (negative = inwards).
        distance: f32,
    },
    /// Catmull-Clark subdivision of the whole object.
    Subdivide {
        /// Object name.
        object: String,
        /// Levels, 1..=4 (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        levels: Option<u32>,
    },
    /// Mirrors the object across the plane through the origin normal to `axis`
    /// and joins the halves.
    Mirror {
        /// Object name.
        object: String,
        /// Mirror axis.
        axis: Axis,
        /// Weld vertices on the mirror plane within this distance (default 1e-4).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        merge_distance: Option<f32>,
    },
    /// Welds vertices closer than `distance`.
    MergeByDistance {
        /// Object name.
        object: String,
        /// Weld distance (> 0).
        distance: f32,
        /// Restrict to these vertex ids; default: current vertex selection,
        /// or all vertices when nothing is selected.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertices: Option<Vec<u32>>,
    },
    /// Inserts edge loops across the quad ring through an edge, or through
    /// each ring the edges of `select` lie on.
    LoopCut {
        /// Object name.
        object: String,
        /// The edge, named by its two vertex ids. Give this or `select`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edge: Option<[u32; 2]>,
        /// Edges by rule (e.g. `{"edges":"vertical"}`): every quad ring
        /// they lie on is cut once.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        select: Option<EdgeSelect>,
        /// Number of loops (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cuts: Option<u32>,
    },
    /// Deletes faces. Edges left without faces are removed; vertices left
    /// without edges are removed unless `keep_isolated_vertices`.
    DeleteFaces {
        /// Object name.
        object: String,
        /// Face ids; default: current face selection.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Keep vertices that end up without edges (default false).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        keep_isolated_vertices: bool,
    },
    /// Simplifies the object to fewer triangles by quadric edge collapse
    /// (`meshforge::ops::decimate`). Give exactly one of `ratio`,
    /// `triangles`, `error`. The result is all triangles and every id changes.
    Decimate {
        /// Object name.
        object: String,
        /// Keep this fraction of the triangles, in (0, 1].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ratio: Option<f32>,
        /// Keep at most this many triangles.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        triangles: Option<u32>,
        /// Collapse while the error stays below this, relative to the
        /// bounding-box diagonal.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<f32>,
        /// Vertices that must not move (their faces are kept).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lock_vertices: Option<Vec<u32>>,
        /// Also lock the vertices of the current selection (default false).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        lock_selection: bool,
        /// Keep edges sharper than this many degrees like seams (default: none).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        feature_angle: Option<f32>,
        /// Never move boundary vertices (default false).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        lock_boundary: bool,
        /// Never remove a small shell entirely (default false).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        keep_shells: bool,
        /// Keep UV seams in place (default true); false lets them move like
        /// any edge (lower shape error, UVs near seams may stretch).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preserve_seams: Option<bool>,
    },
    /// Scales, then rotates, then translates vertices about a pivot.
    Transform {
        /// Object name.
        object: String,
        /// What to move when neither `faces` nor `vertices` is given
        /// (default `selection`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<Target>,
        /// Move the vertices of these faces.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Move these vertices.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertices: Option<Vec<u32>>,
        /// Translation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        translate: Option<[f32; 3]>,
        /// Euler rotation in degrees, applied X, then Y, then Z.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rotate_deg: Option<[f32; 3]>,
        /// Uniform (`2`) or per-axis (`[1,2,1]`) scale.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scale: Option<ScaleArg>,
        /// Pivot for scale and rotation (default `centroid` of the moved vertices).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pivot: Option<Pivot>,
        /// Take the vertices around along, less the further away they are.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        proportional: Option<Proportional>,
    },
    /// Bevels edges (or, with `affect: "vertices"`, vertices): replaces
    /// them with `segments`-step rounded or chamfered strips and corner
    /// patches. Exactly one of `edges`, `faces` (bevel the border of the face
    /// region), `vertices` or `select` names the target; default: the
    /// current selection (a face selection bevels its border). Selects the
    /// new faces.
    Bevel {
        /// Object name.
        object: String,
        /// Edges, each named by its two vertex ids.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edges: Option<Vec<[u32; 2]>>,
        /// Bevel the border edges of this face region.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Vertices: with `affect: "vertices"` these are cut off; otherwise
        /// the edges between two of them are bevelled.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertices: Option<Vec<u32>>,
        /// Edges chosen by a rule: `{"sharper_than_deg":30}` or `{"all":true}`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        select: Option<EdgeSelect>,
        /// `edges` (default) or `vertices`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        affect: Option<BevelAffect>,
        /// Bevel width, measured as `width_mode` says (0 = no-op).
        width: f32,
        /// `offset` (default: distance from the edge along each face),
        /// `width` (across the new strip), `depth` (from the old edge to the
        /// new strip) or `percent` (of the adjacent edge lengths).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width_mode: Option<crate::ops::WidthMode>,
        /// Profile segments, 1..=256 (default 1 = chamfer).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        segments: Option<u32>,
        /// Profile shape in (0, 1): 0.5 circular (default), 0.25 straight,
        /// towards 1 boxy.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<f32>,
        /// Shrink the width where bevels would overlap (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clamp: Option<bool>,
        /// Store custom normals that keep the flat faces flat-shaded and
        /// blend across the bevel (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        harden_normals: Option<bool>,
    },
    /// Repeats the object: linear (`offset` between copies) or radial
    /// (`axis`, total `angle_deg`, `center`), optionally repeated again as
    /// a 2D/3D grid (`count2`/`offset2`, `count3`/`offset3`). Copy 0 keeps
    /// the ids.
    Array {
        /// Object name.
        object: String,
        /// Copies including the original, 1..=10000.
        count: u32,
        /// Linear: translation between copies (default `[1,0,0]`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset: Option<[f32; 3]>,
        /// Radial: `"x"`, `"y"`, `"z"` or a direction.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        axis: Option<crate::modifiers::AxisArg>,
        /// Radial: total angle in degrees (default 360; a full turn spaces
        /// copies `360/count` apart, a partial one puts the last copy at the angle).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        angle_deg: Option<f32>,
        /// Radial: a point on the axis (default origin).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        center: Option<[f32; 3]>,
        /// Weld coincident vertices of neighbouring copies (default 0 = off).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        merge_distance: Option<f32>,
        /// Grid: repeat the whole row this many times along `offset2`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        count2: Option<u32>,
        /// Grid: translation between rows.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset2: Option<[f32; 3]>,
        /// Grid: repeat all rows this many times along `offset3`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        count3: Option<u32>,
        /// Grid: translation between layers.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset3: Option<[f32; 3]>,
        /// Radial: turn each copy with its position (default true); false
        /// keeps copies upright, only moving them around the axis.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rotate_copies: Option<bool>,
    },
    /// Gives the surface thickness: an inner shell plus rim quads along
    /// open boundaries.
    Solidify {
        /// Object name.
        object: String,
        /// Wall thickness (> 0).
        thickness: f32,
        /// Placement in [-1, 1]: -1 grows inwards (default), 1 outwards, 0 centred.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset: Option<f32>,
        /// Keep the wall thickness at corners (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        even_thickness: Option<bool>,
        /// Close open boundaries with rim quads (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill_rim: Option<bool>,
    },
    /// Adds a modifier to the object's non-destructive stack.
    AddModifier {
        /// Object name.
        object: String,
        /// The modifier, e.g. `{"type":"bevel","width":0.02,"segments":3,"angle_deg":30}`.
        modifier: crate::modifiers::ModifierEntry,
        /// Position in the stack (default: the end).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<usize>,
    },
    /// Replaces a modifier's parameters (whole, or only some keys with
    /// `set`) and/or toggles it.
    SetModifier {
        /// Object name.
        object: String,
        /// Stack position.
        index: usize,
        /// New definition (default: keep).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        modifier: Option<crate::modifiers::ModifierEntry>,
        /// Only these keys change, e.g. `{"count":5}`: merged into the
        /// existing modifier and validated (the type cannot change).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        set: Option<serde_json::Map<String, serde_json::Value>>,
        /// Enable or disable (default: keep).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        enabled: Option<bool>,
    },
    /// Removes a modifier from the stack.
    RemoveModifier {
        /// Object name.
        object: String,
        /// Stack position.
        index: usize,
    },
    /// Moves a modifier within the stack.
    MoveModifier {
        /// Object name.
        object: String,
        /// Current position.
        from: usize,
        /// New position.
        to: usize,
    },
    /// Bakes modifiers into the object's mesh: one (`index`, default 0) on
    /// its own, or the whole stack with `all`.
    ApplyModifier {
        /// Object name.
        object: String,
        /// Stack position (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<usize>,
        /// Bake the whole evaluated stack and clear it (default false).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        all: bool,
    },
    /// Replaces the object's whole modifier stack (load a saved stack; an
    /// empty list clears it).
    SetModifiers {
        /// Object name.
        object: String,
        /// The stack, as `query` with `"include":["modifiers"]` returns it.
        modifiers: Vec<crate::modifiers::ModifierEntry>,
    },
    /// UV-unwraps the object into a corner UV layer: automatic or seam-based
    /// charts, LSCM/ARAP flattening, packing into the unit square.
    UvUnwrap {
        /// Object name.
        object: String,
        /// `auto` (default): automatic charts that also respect `seams`;
        /// `seams`: charts are the regions between seams only; `project`:
        /// fast planar projection of normal-direction groups.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        method: Option<UvMethod>,
        /// Extra seam edges, each named by its two vertex ids.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seams: Option<Vec<[u32; 2]>>,
        /// Extra seam edges by rule, e.g. `{"edges":"border","of":{"tag":"top"}}`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seams_select: Option<EdgeSelect>,
        /// Keep the seams already present in `layer` (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keep_seams: Option<bool>,
        /// Gap between charts and to the border, in UV units (default 0.005, max 0.2).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        margin: Option<f32>,
        /// Corner layer to write (default `uv0`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layer: Option<String>,
        /// `isometric` (default, least stretch) or `conformal` (least angle distortion).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        flatten: Option<UvFlatten>,
        /// Packing rotation: `arbitrary` (default), `ninety` or `none`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rotate: Option<UvRotate>,
        /// Auto charts: allowed RMS normal deviation from a chart's
        /// developable proxy, degrees (default 12; smaller = more charts).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_deviation_deg: Option<f32>,
        /// Project charts: largest angle between face normals in one chart,
        /// degrees (default 66; smaller = more charts, less stretch).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        angle_limit_deg: Option<f32>,
        /// Project charts: 0 (default) = every face counts the same when
        /// choosing projection directions, 1 = by face area.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        area_weight: Option<f32>,
        /// `standard` (default: fast, no worse than Blender's Smart UV
        /// Project on the benchmark inputs, one known packing exception) or
        /// `high` (least stretch, fewest seams; slower).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quality: Option<UvQualityLevel>,
        /// Cut at the object's marked seams (`mark_seam`). Default true.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        use_marked_seams: Option<bool>,
        /// Keep pinned UVs (`uv_pin`) in place. Default true.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        use_pins: Option<bool>,
    },
    /// Marks (or clears) UV seams on edges. `uv_unwrap` cuts at marked
    /// seams in every method; they are kept in the session, follow their
    /// edges through edits that keep edge ids, and round-trip through glTF.
    MarkSeam {
        /// Object name.
        object: String,
        /// Edges, each named by its two vertex ids.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edges: Option<Vec<[u32; 2]>>,
        /// Edges by rule, e.g. `{"edges":"border","of":{"tag":"top"}}`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        select: Option<EdgeSelect>,
        /// Mark the edges where this UV layer's islands meet (Blender's
        /// Seams from Islands).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_uv: Option<String>,
        /// Clear instead of mark (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clear: Option<bool>,
    },
    /// Pins (or unpins) UV corners: `uv_unwrap` keeps pinned UVs where they
    /// are and `uv_relax` does not move them.
    UvPin {
        /// Object name.
        object: String,
        /// UV layer (default `uv0`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layer: Option<String>,
        /// Vertices whose corners to pin (default: the selection).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertices: Option<Vec<u32>>,
        /// Every corner of the object.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        all: Option<bool>,
        /// Unpin instead of pin (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clear: Option<bool>,
    },
    /// Stitches UV islands together along seam edges: both sides get the
    /// same UVs (Blender's Stitch).
    UvStitch {
        /// Object name.
        object: String,
        /// UV layer (default `uv0`; must exist).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layer: Option<String>,
        /// Edges, each named by its two vertex ids.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edges: Option<Vec<[u32; 2]>>,
        /// Edges by rule (an edge selector).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        select: Option<EdgeSelect>,
        /// Move islands rigidly onto each other first (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        snap_islands: Option<bool>,
        /// Clear the marked seams of stitched edges (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clear_seams: Option<bool>,
    },
    /// Aligns UVs: rotates islands to the axes, or straightens UV points
    /// onto a line (Blender's Align Rotation / Align).
    UvAlign {
        /// Object name.
        object: String,
        /// UV layer (default `uv0`; must exist).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layer: Option<String>,
        /// `rotate` (default) or `straighten`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<UvAlignMode>,
        /// Straighten: `auto` (default), `u` or `v`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        axis: Option<UvAlignAxis>,
        /// Only the selected faces' islands (rotate) or UV points
        /// (straighten). Default false (rotate) / true when faces are
        /// selected (straighten).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selected_only: Option<bool>,
    },
    /// Measures, equalises or sets texel density (UV size per surface
    /// size) of UV islands, on one object or several together.
    UvTexel {
        /// Object name (or `objects`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        object: Option<String>,
        /// Several objects: one density across all of them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        objects: Option<Vec<String>>,
        /// UV layer (default `uv0`; must exist).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layer: Option<String>,
        /// `measure` (default), `equalize` or `set`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<UvTexelMode>,
        /// `set`: texels per metre at `resolution`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        density: Option<f64>,
        /// Texture size in texels the densities are given for (default 1024).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resolution: Option<u32>,
    },
    /// Packs the UV islands over UDIM tiles (each island inside one tile).
    UvUdim {
        /// Object name.
        object: String,
        /// UV layer (default `uv0`; must exist).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layer: Option<String>,
        /// Tiles to spread over (1 ..= 100, default 4).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tiles: Option<u32>,
        /// `balance` (default) or `keep` (each island's current tile).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        assign: Option<UvUdimAssign>,
        /// Gap between islands and to the tile border, tile units (default 0.005).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        margin: Option<f32>,
    },
    /// Writes lightmap UVs into a second layer (default `uv1`): charts that
    /// never overlap, with a padding in texels at a lightmap resolution
    /// (Blender's Lightmap Pack). Other UV layers are not touched.
    UvLightmap {
        /// Object name.
        object: String,
        /// Layer to write (default `uv1`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layer: Option<String>,
        /// Lightmap resolution in texels, 16 ..= 16384 (default 1024).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resolution: Option<u32>,
        /// Gap between charts and to the border, texels (default 2, max 64).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        padding: Option<f32>,
        /// `auto` (default: low-stretch charts), `faces` (one chart per
        /// face) or `seams` (the marked seams).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        islands: Option<LightmapIslandsArg>,
        /// `standard` (default) or `high`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quality: Option<UvQualityLevel>,
    },
    /// Relaxes existing UVs towards the 3D shape (less stretch), island by
    /// island, keeping pins, island size and place (Blender's Minimize
    /// Stretch).
    UvRelax {
        /// Object name.
        object: String,
        /// UV layer (default `uv0`; must exist).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layer: Option<String>,
        /// Most iterations per island (1 ..= 1000, default 20).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        iterations: Option<u32>,
        /// Only the selected faces' UVs move (default false: all).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selected_only: Option<bool>,
    },
    /// Changes the object's selection. Not recorded in undo history.
    Select {
        /// Object name.
        object: String,
        /// What to select.
        select: Selector,
        /// How to combine with the current selection (default `replace`).
        #[serde(default, skip_serializing_if = "SelectMode::is_replace")]
        mode: SelectMode,
    },
    /// Reads information. Without `object`, lists the session's objects.
    Query {
        /// Object name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        object: Option<String>,
        /// A scene table: `"*"` (every object) or object names; one row per
        /// object (see [`SceneRow`]). The default without `object`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        objects: Option<NameList>,
        /// What to report (default `["counts","bbox","selection"]` for one
        /// object, `["bbox","closed"]` for a scene table; `["objects"]`
        /// lists objects and skeletons).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include: Option<Vec<QueryItem>>,
        /// Faces for `faces` detail; default: current face selection.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Vertices for `vertices` detail; default: current selection's vertices.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertices: Option<Vec<u32>>,
        /// Maximum faces / vertices listed (default 256).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<usize>,
    },
    /// Imports `.glb` / `.gltf` bytes (base64). Adds one object per mesh node
    /// and one skeleton per skin.
    ImportGltf {
        /// Base64 bytes (a `data:...;base64,` prefix is accepted).
        data: String,
        /// Name (single object) or name prefix (`name/node`) for the new objects.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Keep the file's node tree, cameras, lights and shared meshes (default true; a flat file without cameras, lights or instances imports the same either way).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keep_nodes: Option<bool>,
    },
    /// Imports Wavefront OBJ bytes (base64) as one object.
    ImportObj {
        /// Base64 bytes.
        data: String,
        /// Object name (default `obj`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// Exports objects (default all) and their skeletons as binary glTF,
    /// returned base64 in `glb_base64`.
    ExportGlb {
        /// Object names; default all.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        objects: Option<Vec<String>>,
        /// Export the meshes with their modifier stacks evaluated (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        apply_modifiers: Option<bool>,
        /// Normals to write (default `auto`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        normals: Option<NormalsArg>,
        /// Hard-edge angle for `auto`, degrees (default 30).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        angle_deg: Option<f32>,
        /// Where the caller should write the file. Echoed in the result; the
        /// core never touches the filesystem (the CLI writes it).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        /// Also write the current pose (see `pose`) as a one-key animation
        /// clip named `pose`, so a glTF viewer can show it (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pose_clip: Option<bool>,
        /// Write the session's actions over the exported objects and
        /// skeletons as glTF animations (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        animations: Option<bool>,
        /// Write normal offsets with the shape keys' morph targets (default
        /// true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        morph_normals: Option<bool>,
        /// Skin influences written per vertex: 4 (`JOINTS_0`, default; what
        /// three.js reads) or 8 (adds `JOINTS_1` where a vertex has more).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_influences: Option<u32>,
        /// Also export hidden objects (`set_visibility`; default false:
        /// they are left out).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include_hidden: Option<bool>,
        /// Scatter instances as plain `nodes` (default) or `gpu` (`EXT_mesh_gpu_instancing`, smaller; the viewer must support it).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instancing: Option<InstancingArg>,
    },
    /// Sets session limits; without fields, reports them. Not recorded in
    /// undo history.
    SetLimits {
        /// Largest face count an op may produce for one object.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_faces: Option<u64>,
        /// Largest face count of all objects together.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_total_faces: Option<u64>,
        /// Result form of later commands without a `"reply"` key.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default_reply: Option<super::ReplyMode>,
    },
    /// Insets faces inside their outline, joined by a ring of quads.
    Inset {
        /// Object name.
        object: String,
        /// Face ids; default: current face selection.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// How far the outline moves inwards (>= 0).
        thickness: f32,
        /// Then move the inset faces along their normals (default 0;
        /// negative = into the surface).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        depth: Option<f32>,
        /// Inset each face on its own instead of the selection as one region
        /// (default false).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        individual: bool,
    },
    /// Moves vertices along their normals by seeded fractal noise.
    Displace {
        /// Object name.
        object: String,
        /// Noise settings.
        noise: NoiseArg,
        /// Displace only the vertices of these faces.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Displace only these vertices.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertices: Option<Vec<u32>>,
    },
    /// Creates or updates a named material and assigns it to an object or
    /// to some of its faces.
    SetMaterial {
        /// Object name.
        object: String,
        /// Material name (default: the object name). An existing material of
        /// that name is reused, and updated if colour etc. are given.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Linear `[r, g, b]` or `[r, g, b, a]`, each 0..=1 (default 0.8 grey).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<Vec<f32>>,
        /// 0..=1 (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metallic: Option<f32>,
        /// 0..=1 (default 0.8).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        roughness: Option<f32>,
        /// `object` (default: every face) or `selection` (the face selection).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<Target>,
        /// Assign to these faces only.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Base colour map (sRGB; multiplied by `color`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base_color_texture: Option<Box<TextureSlot>>,
        /// Metallic-roughness map (roughness in G, metallic in B; multiplied
        /// by the factors).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metallic_roughness_texture: Option<Box<TextureSlot>>,
        /// Tangent-space normal map (`strength` = glTF `scale`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        normal_texture: Option<Box<TextureSlot>>,
        /// Ambient occlusion map (R channel; `strength` = glTF `strength`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        occlusion_texture: Option<Box<TextureSlot>>,
        /// Emissive map (sRGB; multiplied by `emissive`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        emissive_texture: Option<Box<TextureSlot>>,
        /// Anisotropy direction map (`KHR_materials_anisotropy`; hair flow).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        anisotropy_texture: Option<Box<TextureSlot>>,
        /// Anisotropy strength 0..=1 (default 1 with a map, else 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        anisotropy_strength: Option<f32>,
        /// Rotation of the anisotropy direction, radians (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        anisotropy_rotation: Option<f32>,
        /// Texture maps to remove from the material.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clear_textures: Option<Vec<TextureMap>>,
        /// Linear emissive colour `[r, g, b]`, each 0..=1 (default black).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        emissive: Option<Vec<f32>>,
        /// Multiplies `emissive` (`KHR_materials_emissive_strength`; default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        emissive_strength: Option<f32>,
        /// `opaque`, `mask` (cut out below `alpha_cutoff`) or `blend`.
        /// Default: `blend` when the colour's alpha is below 1.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        alpha_mode: Option<AlphaModeArg>,
        /// Alpha below this is cut out with `alpha_mode` `mask` (default 0.5).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        alpha_cutoff: Option<f32>,
        /// Render both sides of each face (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        double_sided: Option<bool>,
    },
    /// Loads a texture image (PNG, JPEG, WebP or KTX2 bytes, kept as they
    /// are) for `set_material`'s texture maps, or names an external image
    /// URI the export refers to.
    LoadImage {
        /// Name the texture maps use (default `image`, made unique).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// The image file's bytes, base64.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data: Option<String>,
        /// A file path: read by the meshforge CLI, which sends `data`
        /// instead (the library and wasm need `data`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        /// An external URI written into the glTF as is (no bytes embedded).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uri: Option<String>,
    },
    /// Generates procedural PBR textures (base colour, normal, packed
    /// occlusion-roughness-metallic) from a preset or a recipe, seeded and
    /// seamless, as session images; with `object`, also makes a material
    /// using them and assigns it (like `set_material`).
    GenerateTexture {
        /// Image name prefix: images are `<name>_base_color`,
        /// `<name>_normal`, `<name>_orm` (default: the preset name, or
        /// `texture`). Reusing a name replaces those images.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// A built-in recipe: wood, stone, brick, metal, fabric, grass,
        /// dirt, rust, tiles, marble.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preset: Option<String>,
        /// A recipe object (layers of noise/voronoi/wave/gradient/brick/
        /// checker patterns, colour ramps, maps); see docs/command-api.md.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recipe: Option<serde_json::Value>,
        /// Texture side, texels, 1..=4096 (default: the recipe's, 1024 for
        /// presets).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<u32>,
        /// Seed (default: the recipe's). Same seed, same texels.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<u32>,
        /// Seamless tiling (default: the recipe's, true for presets).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tileable: Option<bool>,
        /// Object to give the material (optional).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        object: Option<String>,
        /// Material name (default: `name`). Needs `object`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        material: Option<String>,
        /// UV scale of the texture slots, e.g. `[4, 4]` repeats the tile 4
        /// times across the UVs. Needs `object`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uv_scale: Option<[f32; 2]>,
        /// `object` (default: every face) or `selection`. Needs `object`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<Target>,
        /// Assign to these faces only. Needs `object`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// `tile` (default: a seamless tile repeated over the UVs) or
        /// `triplanar` (baked onto the object's own uv0 layout from its
        /// surface, no seams or stretching across UV islands). Triplanar
        /// needs `object`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        projection: Option<ProjectionArg>,
        /// Triplanar: world units per tile of the pattern (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scale: Option<f32>,
        /// Triplanar: blend sharpness between the three projections,
        /// 0..=64 (default 4).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sharpness: Option<f32>,
    },
    /// Bakes ambient occlusion of an object into a session image (PNG) over
    /// one of its UV sets, for a material's occlusion map. Not an undo step;
    /// the object does not change.
    BakeAo {
        /// Object to bake.
        object: String,
        /// Image name to store (default `<object>_ao`); an existing image of
        /// that name is replaced.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<String>,
        /// Square size in texels (default 1024).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<u32>,
        /// Width in texels (default `size`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<u32>,
        /// Height in texels (default `size`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<u32>,
        /// Rays per texel (default 64).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        samples: Option<u32>,
        /// Occlusion distance in scene units (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        distance: Option<f32>,
        /// Edge-aware denoise passes, 0..=8 (default 0: off).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        denoise: Option<u32>,
        /// Sampling seed (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<u64>,
        /// Edge padding in texels (default 16).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        margin: Option<u32>,
        /// UV set to bake into, 0..=7 (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uv: Option<u32>,
        /// Shading normals: `mesh` (default), `smooth` or `flat`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        normals: Option<BakeNormalsArg>,
        /// Objects that cast occlusion besides the object itself (default:
        /// every other object; `[]` for the object alone).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        occluders: Option<Vec<String>>,
        /// PNG bits per channel, 8 (default) or 16.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bit_depth: Option<u8>,
        /// Bake the meshes with their modifier stacks evaluated (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        apply_modifiers: Option<bool>,
    },
    /// Bakes a normal map (and optionally a height map) from detailed
    /// source objects onto an object's UV set: the high-to-low bake. Not an
    /// undo step; the objects do not change.
    BakeNormal {
        /// Object to bake into (the low-detail one, with UVs).
        object: String,
        /// Detailed objects to take the normals from.
        source: Vec<String>,
        /// Image name to store (default `<object>_normal`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<String>,
        /// Square size in texels (default 1024).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<u32>,
        /// Width in texels (default `size`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<u32>,
        /// Height in texels (default `size`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<u32>,
        /// `tangent` (default, glTF's normal map) or `object`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<NormalSpaceArg>,
        /// Cage extrusion: rays start this far outside the object (default
        /// 1% of its bounding-box diagonal).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        extrusion: Option<f32>,
        /// Longest ray from the cage; 0 = unlimited (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_distance: Option<f32>,
        /// Samples per texel over its footprint (default 1, the centre).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        samples: Option<u32>,
        /// Jitter seed (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<u64>,
        /// Edge padding in texels (default 16).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        margin: Option<u32>,
        /// UV set to bake into, 0..=7 (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uv: Option<u32>,
        /// The object's shading normals: `mesh` (default), `smooth`, `flat`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        normals: Option<BakeNormalsArg>,
        /// Also store a height map (16-bit) under this name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height_image: Option<String>,
        /// Height mapped to 0 and 1 in the height map (default: the largest found).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height_range: Option<f32>,
        /// PNG bits per channel, 8 (default) or 16.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bit_depth: Option<u8>,
        /// Bake the meshes with their modifier stacks evaluated (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        apply_modifiers: Option<bool>,
    },
    /// Bakes a curvature map (mean curvature: convex light, concave dark)
    /// into an object's UV set. Not an undo step.
    BakeCurvature {
        /// Object to bake.
        object: String,
        /// Image name to store (default `<object>_curvature`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<String>,
        /// Square size in texels (default 1024).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<u32>,
        /// Width in texels (default `size`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<u32>,
        /// Height in texels (default `size`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<u32>,
        /// `signed` (default), `convexity` or `cavity`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<CurvatureModeArg>,
        /// Curvature (1 / scene units) to texel scale; 0 = automatic (default).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scale: Option<f32>,
        /// Edge padding in texels (default 16).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        margin: Option<u32>,
        /// UV set to bake into, 0..=7 (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uv: Option<u32>,
        /// PNG bits per channel, 8 (default) or 16.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bit_depth: Option<u8>,
        /// Bake the mesh with its modifier stack evaluated (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        apply_modifiers: Option<bool>,
    },
    /// Bakes a thickness map (rays into the object: 1 = at least
    /// `distance` thick, towards 0 = thin) into its UV set. Not an undo step.
    BakeThickness {
        /// Object to bake.
        object: String,
        /// Image name to store (default `<object>_thickness`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<String>,
        /// Square size in texels (default 1024).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<u32>,
        /// Width in texels (default `size`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<u32>,
        /// Height in texels (default `size`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<u32>,
        /// Rays per texel (default 64).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        samples: Option<u32>,
        /// Thickness that reads as 1 (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        distance: Option<f32>,
        /// Sampling seed (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<u64>,
        /// Shading normals: `mesh` (default), `smooth` or `flat`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        normals: Option<BakeNormalsArg>,
        /// Edge padding in texels (default 16).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        margin: Option<u32>,
        /// UV set to bake into, 0..=7 (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uv: Option<u32>,
        /// PNG bits per channel, 8 (default) or 16.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bit_depth: Option<u8>,
        /// Bake the mesh with its modifier stack evaluated (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        apply_modifiers: Option<bool>,
    },
    /// Bakes lightmaps: the scene's diffuse lighting (direct + indirect,
    /// irradiance / π, without albedo) into each object's lightmap UV set
    /// (uv1 from `uv_lightmap`). Not an undo step.
    BakeLightmap {
        /// Objects to bake (default all); every object takes part in the lighting.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        objects: Option<Vec<String>>,
        /// Lights (suns and point lights); emissive materials light too.
        #[serde(default)]
        lights: Vec<LightArg>,
        /// Lightmap size in texels, square, per object (default 512).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<u32>,
        /// Samples per texel (default 64): points over the texel, each with
        /// direct light and one indirect path.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        samples: Option<u32>,
        /// Diffuse bounces (default 3; 0 = direct only).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bounces: Option<u32>,
        /// Edge-aware denoise passes, 0..=8 (default 0: off).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        denoise: Option<u32>,
        /// Sampling seed (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<u64>,
        /// Edge padding in texels (default 4).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        margin: Option<u32>,
        /// Lightmap UV set (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uv: Option<u32>,
        /// Scale applied before writing the PNG (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exposure: Option<f32>,
        /// PNG bits per channel, 16 (default) or 8.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bit_depth: Option<u8>,
        /// Use the meshes with their modifier stacks evaluated (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        apply_modifiers: Option<bool>,
    },
    /// Paints vertex colours (linear RGBA per face corner, exported as glTF
    /// `COLOR_0`): a solid colour or a gradient, on every face, the
    /// selection, given faces or the corners around given vertices.
    PaintVertexColors {
        /// Object name.
        object: String,
        /// Linear `[r, g, b]` or `[r, g, b, a]`, each 0..=1.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<Vec<f32>>,
        /// A gradient instead of a solid colour.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gradient: Option<GradientArg>,
        /// `object` (default: every face) or `selection` (the faces or
        /// vertices selected).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<Target>,
        /// Paint these faces only.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Paint the corners around these vertices only.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertices: Option<Vec<u32>>,
        /// Remove the object's vertex colours instead (default false).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        remove: bool,
    },
    /// Copies an object to a new object, optionally transformed.
    Duplicate {
        /// Source object.
        object: String,
        /// New name (default: the source name made unique, `crate.1`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Translation of the copy.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        translate: Option<[f32; 3]>,
        /// Rotation of the copy, Euler degrees X then Y then Z.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rotate_deg: Option<[f32; 3]>,
        /// Scale of the copy.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scale: Option<ScaleArg>,
        /// Pivot for scale and rotation (default `centroid`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pivot: Option<Pivot>,
        /// Share the source's mesh instead of copying it (default false): stored once, written once in glTF.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        linked: Option<bool>,
        /// Linked: an edit of one changes `all` (default) or makes that one `single_user`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on_edit: Option<LinkedEdit>,
    },
    /// Merges objects into one (shells stay separate; materials, UVs and
    /// other attributes are kept per part).
    Join {
        /// Objects to join (at least 2), in order.
        objects: Vec<String>,
        /// Name of the result (default: the first object's name).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Keep the source objects (default false: they are removed).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        keep_sources: bool,
    },
    /// Reverts the last recorded commands.
    Undo {
        /// Steps (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        steps: Option<u32>,
    },
    /// Re-applies undone commands.
    Redo {
        /// Steps (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        steps: Option<u32>,
    },
    /// Imports STL bytes (base64; binary or ASCII) as one object, welding
    /// coincident corners into a half-edge mesh. Non-manifold input is
    /// repaired and reported in `import` and `warnings`.
    ImportStl {
        /// Base64 bytes (a `data:...;base64,` prefix is accepted).
        data: String,
        /// Object name (default `stl`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Weld corners closer than this (default 1e-5; 0 = exact matches only).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        weld_distance: Option<f32>,
        /// The file is Z-up (3D printing, CAD): turn it to meshforge's Y-up
        /// (default false: coordinates kept as they are).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        z_up: Option<bool>,
    },
    /// Exports objects (default all) as one binary STL (triangulated),
    /// returned base64 in `stl_base64`.
    ExportStl {
        /// Object names; default all.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        objects: Option<Vec<String>>,
        /// Export the meshes with their modifier stacks evaluated (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        apply_modifiers: Option<bool>,
        /// Write Z-up (turn meshforge's Y-up to Z-up; default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        z_up: Option<bool>,
        /// Where the caller should write the file. Echoed in the result; the
        /// core never touches the filesystem (the CLI writes it).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        /// Write posed objects in their pose (see `pose`; default false:
        /// the bind pose).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        posed: Option<bool>,
        /// Also export hidden objects (`set_visibility`; default false:
        /// they are left out).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include_hidden: Option<bool>,
    },
    /// A helix along +Y: by default a tube swept along it (a spring, a
    /// coil) as a new object; with `"output":"path"` only its points (a path
    /// for sweeps), and no object.
    Helix {
        /// Object name (default `helix`, made unique).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Start radius (default 0.5).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        radius: Option<f32>,
        /// Rise per turn (default 0.25).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pitch: Option<f32>,
        /// Turns (default 3; fractions allowed).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turns: Option<f32>,
        /// End radius as a fraction of `radius` (default 1; 0.5 = cone-like).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        taper: Option<f32>,
        /// `right` (default) or `left`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handedness: Option<Handedness>,
        /// Path segments per turn (default 32).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        segments_per_turn: Option<u32>,
        /// Translation of the result (default origin).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        center: Option<[f32; 3]>,
        /// Tube radius (default 0.05).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tube_radius: Option<f32>,
        /// Segments around the tube (default 8).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tube_segments: Option<u32>,
        /// Close the tube ends (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        capped: Option<bool>,
        /// `tube` (default: a new object) or `path` (points only).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<HelixOutput>,
    },
    /// A threaded rod along Y (a bolt shaft), centred: a closed manifold
    /// shell with a trapezoid screw thread.
    Thread {
        /// Object name (default `thread`, made unique).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Major (crest) radius (default 0.25).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        radius: Option<f32>,
        /// Rod length (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        length: Option<f32>,
        /// Crest to crest (default 0.1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pitch: Option<f32>,
        /// Thread depth, crest to root (default 0.6 x pitch; below radius).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        depth: Option<f32>,
        /// Vertices around (default 32).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        segments: Option<u32>,
        /// Vertex rows per pitch (default 12).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rows_per_pitch: Option<u32>,
        /// `right` (default) or `left`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handedness: Option<Handedness>,
        /// Fade the thread out over one pitch at each end (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        runout: Option<bool>,
        /// Translation of the result (default origin).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        center: Option<[f32; 3]>,
    },
    /// Replaces `object` by `object <mode> with`. Both must be closed; `with`
    /// is left unchanged.
    Boolean {
        /// The object that receives the result.
        object: String,
        /// The second operand.
        with: String,
        /// `union`, `difference` (object minus with) or `intersection`.
        mode: BooleanMode,
    },
    /// Saves the whole scene (objects, selections, modifiers, skeletons,
    /// materials) under a name. Unchanged objects are shared, not copied.
    Checkpoint {
        /// Checkpoint name; an existing one is replaced.
        name: String,
    },
    /// Puts the scene back to a checkpoint (one undo step; the checkpoint
    /// is kept).
    Restore {
        /// Checkpoint name.
        name: String,
    },
    /// Lists the checkpoints with their memory.
    ListCheckpoints {},
    /// Deletes a checkpoint (frees its memory; not undoable).
    DropCheckpoint {
        /// Checkpoint name.
        name: String,
    },
    /// Adds a tag (your own name, e.g. `handle`, or a built-in one) to faces.
    Tag {
        /// Object name.
        object: String,
        /// Tag name: 1-32 of a-z, 0-9, `_`, `-`, starting with a letter.
        name: String,
        /// Face ids; default: current face selection.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
    },
    /// Removes a tag from faces.
    Untag {
        /// Object name.
        object: String,
        /// Tag name.
        name: String,
        /// Face ids; default: current face selection.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
    },
    /// Adds a new object: a closed 2D `profile` swept along a 3D `path`
    /// with rotation-minimizing frames (`meshforge::ops::sweep`). Faces are
    /// grouped `side`, `cap_start`, `cap_end` (see `face_groups` in the
    /// result).
    Sweep {
        /// Closed outline `[[x, y], ...]` (3+ points, either winding); x
        /// runs across the path, y along `up`.
        profile: Vec<[f32; 2]>,
        /// Path points `[[x, y, z], ...]` (2+; 3+ when closed).
        path: Vec<[f32; 3]>,
        /// Object name. Default `sweep`, made unique.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// The path is a loop (default false; also inferred when the last
        /// point repeats the first).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        closed: bool,
        /// Catmull-Rom samples per path segment (default: the polyline as given).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        smooth: Option<u32>,
        /// Twist from start to end, degrees (default 0; closed: multiple of 360).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        twist_deg: Option<f32>,
        /// Profile scale: one number, or `[start, end]` (linear in length).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scale: Option<SweepScale>,
        /// Close the ends of an open path (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caps: Option<bool>,
        /// Where the profile's +y points at the start (default +Y; +Z for a
        /// path starting along Y).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        up: Option<[f32; 3]>,
        /// Where the profile is wider than a turn: `clamp` (default) or `warn`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tight_turns: Option<TightTurnsArg>,
    },
    /// Adds a new object: a circle swept along a path (a pipe), optionally
    /// hollow. Also accepted as `tube`.
    #[serde(alias = "tube")]
    Pipe {
        /// Path points `[[x, y, z], ...]` (2+; 3+ when closed).
        path: Vec<[f32; 3]>,
        /// Outer radius.
        radius: f32,
        /// Object name. Default `pipe`, made unique.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Hollow: inner radius, below `radius` (default: solid).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        inner_radius: Option<f32>,
        /// Segments around (default 16).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        segments: Option<u32>,
        /// The path is a loop (default false).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        closed: bool,
        /// Catmull-Rom samples per path segment (default: the polyline).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        smooth: Option<u32>,
        /// Radius scale: one number, or `[start, end]` (a taper).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scale: Option<SweepScale>,
        /// Close the ends of an open path (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caps: Option<bool>,
        /// Where the radius is wider than a turn: `clamp` (default) or `warn`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tight_turns: Option<TightTurnsArg>,
    },
    /// Spins a 2D profile of `[r, y]` points around an axis into a new
    /// object (lathe): vases, mugs, lamp posts, pawns, barrels. Also
    /// accepted as `"op":"lathe"`.
    #[serde(alias = "lathe")]
    Revolve {
        /// Outline as `[r, y]` points: `r` = distance from the axis (>= 0),
        /// `y` = position along it. `r = 0` ends become poles.
        profile: Vec<[f32; 2]>,
        /// Object name. Default `revolve`, made unique.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Steps around (default 24).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        segments: Option<u32>,
        /// Sweep angle in degrees, (0, 360] (default 360). Partial sweeps are open.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        angle_deg: Option<f32>,
        /// Axis the profile's `y` runs along (default y).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        axis: Option<Axis>,
        /// The profile is a closed loop (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        closed: Option<bool>,
        /// Cap open ends that are off the axis (default true; full turns only).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caps: Option<bool>,
        /// Profile point indices with a hard crease; stores normals
        /// (export with `"normals":"keep"` to use them).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sharp: Option<Vec<u32>>,
        /// Translation applied after construction (default origin).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        center: Option<[f32; 3]>,
    },
    /// Skins two or more closed cross-sections into a new object: sword
    /// blades, tree trunks, bottles, table legs.
    Loft {
        /// Sections in order, at least 2.
        sections: Vec<LoftSectionArg>,
        /// Object name. Default `loft`, made unique.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Close both ends with flat polygons (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caps: Option<bool>,
    },
    /// Builds a four-legged animal: one smooth skinned body with eyes, a
    /// baked coat texture, a skeleton named by joint role, weights, `idle`
    /// and `walk` clips, and a hidden far version (see
    /// [`crate::ops::creature`]). Numbers out of range are clamped and
    /// named in `warnings`; unknown names and bad colours are errors.
    Animal {
        /// Object name. Default: the species, made unique.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Which look: 2 (default, since 0.8.0), or 1 for the animals of meshforge 0.7.0.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<u32>,
        /// `dog` (default), `cat` or `fox`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        species: Option<AnimalSpeciesArg>,
        /// Drives every random choice (coat pattern; default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<u32>,
        /// Height at the withers, metres, 0.08..=3 (default per species).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<f32>,
        /// Shape dial 0..=1, 0.5 = average: leg length.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        leg_length: Option<f32>,
        /// Shape dial: body length.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body_length: Option<f32>,
        /// Shape dial: how round the body is.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        girth: Option<f32>,
        /// Shape dial: chest depth.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chest_depth: Option<f32>,
        /// Shape dial: neck length.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        neck_length: Option<f32>,
        /// Shape dial: muzzle length.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        muzzle_length: Option<f32>,
        /// Part scale, 1 = unchanged, 0.6..=1.6: head.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head_size: Option<f32>,
        /// Part scale, 0.7..=1.5: eyes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        eye_size: Option<f32>,
        /// Part scale, 0.5..=1.8: ears.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ear_size: Option<f32>,
        /// Part scale, 0.3..=1.8: tail.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tail_length: Option<f32>,
        /// `pointed`, `round` or `floppy` (default per species).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ear_shape: Option<EarShapeArg>,
        /// Amount 0..=1, 0 = none: tail curling up (default per species).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tail_curl: Option<f32>,
        /// Main coat colour, `#rrggbb` (default per species).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        coat: Option<String>,
        /// Second coat colour, `#rrggbb` (default by pattern: a darker `coat`
        /// for stripes, saddle and spots, else pale; per species in version 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        coat2: Option<String>,
        /// `solid`, `belly`, `saddle`, `patches`, `spots`, `stripes` or
        /// `socks`, in the second colour (default per species).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pattern: Option<CoatPatternArg>,
        /// Amount 0..=1, 0 = none: pattern strength (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pattern_amount: Option<f32>,
        /// Iris colour, `#rrggbb`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        eye_color: Option<String>,
    },
    /// Builds a whole game prop from a few parameters (chair, table,
    /// stool, barrel, crate, house, fence, lamp post, staircase, bridge,
    /// potion bottle, sword, axe, shield, tree, rock). Closed parts on
    /// y = 0, UVs,
    /// materials, and a face tag per part (`seat`, `legs`, `roof`, ...)
    /// for follow-up edits.
    Asset {
        /// What to build.
        kind: AssetKindArg,
        /// Object name. Default: the kind, made unique.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Overall size `[x, y, z]` in metres (default per kind).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<[f32; 3]>,
        /// Where the base centre goes (default origin).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        center: Option<[f32; 3]>,
        /// Turn about +Y in degrees (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rotate_deg: Option<f32>,
        /// Steps around round parts (default 32).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        segments: Option<u32>,
        /// Chair: seat top above the ground (default half the height).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seat_height: Option<f32>,
        /// Chair: backrest (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        back: Option<bool>,
        /// Chair: armrests (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        arms: Option<bool>,
        /// Table, stool, shield: outline; tree: round (leafy), cone (pine)
        /// or palm.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shape: Option<ShapeArg>,
        /// Table: rails under a rect top (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        apron: Option<bool>,
        /// Barrel: hoops 0..=8 (default 4).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hoops: Option<u32>,
        /// Barrel: middle radius / end radius - 1, 0..=0.5 (default 0.15).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bulge: Option<f32>,
        /// Crate: diagonal braces (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        braces: Option<bool>,
        /// House: floors 1..=4 (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        floors: Option<u32>,
        /// House: roof style (default gable).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        roof: Option<RoofArg>,
        /// House: front door (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        door: Option<bool>,
        /// House: windows per floor, front and back, 0..=8 (default 2).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        windows: Option<u32>,
        /// House: chimney (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chimney: Option<bool>,
        /// Fence: panels, 1..=32 (default 3).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        panels: Option<u32>,
        /// Fence: pickets per panel, 0..=16 (default 4).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pickets: Option<u32>,
        /// Potion bottle: liquid level, 0 or 0.05..=1 (default 0.7).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill: Option<f32>,
        /// Axe: two blades (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        double: Option<bool>,
        /// Stool: legs, 3..=6 (default 3).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        legs: Option<u32>,
        /// Stool: rungs (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rungs: Option<bool>,
        /// Staircase: steps, 2..=64 (default about 18 cm each).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        steps: Option<u32>,
        /// Staircase, bridge: handrails (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rails: Option<bool>,
        /// Bridge: deck rise to the middle, 0..=0.8 of its height
        /// (default 0.4).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        arch: Option<f32>,
        /// Tree: leaf clusters or tiers, 1..=8 (default 4).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        crowns: Option<u32>,
        /// Rock: stones, 1..=6 (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pieces: Option<u32>,
        /// Tree, rock, market stall, well: variation (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<u32>,
        /// Treasure chest: lid angle, degrees, 0..=110 (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        open: Option<f32>,
        /// Textured materials (default true); false: flat colours.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        textures: Option<bool>,
        /// The simple version for a distance (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        far: Option<bool>,
    },
    /// Builds a ready-made vehicle: a body and four wheels as separate
    /// objects, standing on y = 0 and facing +Z, with materials, textures
    /// and part tags. The wheels are children of the body, each with its
    /// origin at its hub.
    Vehicle {
        /// Which vehicle (default car).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style: Option<VehicleStyleArg>,
        /// Put before the objects' names: `taxi` gives `taxi_body`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Paint: a name, `#rrggbb` or linear RGB. Default: by `seed`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<VehicleColor>,
        /// Bumper to bumper, metres (default: the style's).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        length: Option<f32>,
        /// Where the middle of its place on the ground goes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        center: Option<[f32; 3]>,
        /// Wheel radius, a factor 0.75..=1.35 (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wheel_size: Option<f32>,
        /// Cabin height, a factor 0.7..=1.4 (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cabin_height: Option<f32>,
        /// Room under the body, a factor 0.7..=2.5 (default 1). Below
        /// [`crate::ops::lowest_vehicle_ride`] it changes nothing (warned).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ride_height: Option<f32>,
        /// Picks wheel design and default colour (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<u32>,
        /// Roof rack (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        roof_rack: Option<bool>,
        /// Rear wing (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        spoiler: Option<bool>,
        /// Spare wheel (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        spare_wheel: Option<bool>,
        /// The version for far away, a quarter of the triangles (default
        /// false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        far: Option<bool>,
    },
    /// A garment sewn from a pattern around a form (`tshirt`: front,
    /// back and two set-in sleeves with smooth outlines, welded seams,
    /// even triangles; `cap`: a six- or five-panel cap crown, or any
    /// crown `pattern`, sewn and shaped on a hat block), or the built-in
    /// dress form (`dress_form`), as a new object ready for
    /// `cloth_simulate`.
    Garment {
        /// What to make.
        kind: GarmentKindArg,
        /// Object name. Default: the kind, made unique.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Dress_form: with arm stubs (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        arms: Option<bool>,
        /// Tshirt: the object to fit around (closed, Y up, facing +Z, centred on the Y axis). Default: the built-in dress form.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        form: Option<String>,
        /// Tshirt: about this many vertices, 500..=200000 (default 6000).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_vertices: Option<u32>,
        /// Tshirt: chest circumference, m (default 1.04).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chest: Option<f32>,
        /// Tshirt: shoulder beside the neck to the hem (default 0.54).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        length: Option<f32>,
        /// Tshirt: top of the sleeve cap to the cuff (default 0.17).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sleeve_length: Option<f32>,
        /// Tshirt: sleeve opening circumference (default 0.32).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cuff: Option<f32>,
        /// Tshirt: neck opening between the shoulder seams (default 0.17).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        neck_width: Option<f32>,
        /// Tshirt: front neckline depth (default 0.075).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        neck_depth: Option<f32>,
        /// Tshirt: back neckline depth (default 0.02).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        back_neck_depth: Option<f32>,
        /// Tshirt: shoulder point to shoulder point (default 0.38).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shoulder_width: Option<f32>,
        /// Tshirt: shoulder seam fall (default 0.045).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shoulder_drop: Option<f32>,
        /// Tshirt: shoulder line to underarm (default 0.22).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        armhole_depth: Option<f32>,
        /// Tshirt: sleeve cap height (default 0.08).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cap_height: Option<f32>,
        /// Cap: head circumference, the band's length (default 0.58).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        circumference: Option<f32>,
        /// Cap: band straight up to the crown point (default 0.115).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        crown_height: Option<f32>,
        /// Cap: 6 or 5 panels (default 6).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        panel_count: Option<u32>,
        /// Cap: seam allowance of the cutting lines (default 0.01).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seam_allowance: Option<f32>,
        /// Cap: stiffened front panels (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        structured: Option<bool>,
        /// Cap: a custom crown pattern instead of the drafted one:
        /// `{panels: [{name, edges: [{name, points: [[x, y], ...]}]}],
        /// seams: [{a: [panel, edge], b: [panel, edge]}], front?: [panel]}`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pattern: Option<serde_json::Value>,
        /// Cap: refuse a pattern whose seams' two edges differ in length by
        /// more than 1 % (default false: sew them, the difference eased in,
        /// and warn).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        strict_seams: Option<bool>,
        /// Cap: the band's shape, `{oval: [half_x, half_z]}` or `{curve:
        /// [[x, z], ...]}` (default round), scaled to the band's length.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        band_shape: Option<serde_json::Value>,
        /// Tshirt: waist shaping, `boxy` (default), `regular` or `slim`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fit: Option<GarmentFitArg>,
    },
    /// Adds 3D text: the string extruded along Z into closed solids (one
    /// object, or one per glyph), faces tagged `front` / `back` / `side`.
    CreateText {
        /// The text; `\n` starts a new line.
        text: String,
        /// Object name (or the prefix `name/0`, `name/1`, ... with
        /// `per_glyph`). Default: `text`, made unique.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Height of a capital letter (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<f32>,
        /// Extrusion depth along Z (default 0.2).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        depth: Option<f32>,
        /// Horizontal alignment of each line about x = 0 (default center).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        align: Option<TextAlign>,
        /// Vertical placement about y = 0 (default center).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        valign: Option<TextVAlign>,
        /// Extra space between letters as a fraction of `size` (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        letter_spacing: Option<f32>,
        /// Line distance as a multiple of the font's (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line_spacing: Option<f32>,
        /// One object per glyph (default false: one object).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        per_glyph: Option<bool>,
        /// Translation applied after layout (default origin).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        center: Option<[f32; 3]>,
        /// Font: `builtin` (default) or the name of a `load_font`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        font: Option<String>,
        /// Bevel width on the front and back edges (default 0 = sharp).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bevel: Option<f32>,
        /// Rings across the bevel: 1 = chamfer, more = rounder (default 2).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bevel_segments: Option<u32>,
        /// Straight pieces per outline curve of a loaded font (default 8).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        curve_segments: Option<u32>,
        /// Set the text along this curve object (its first spline): lines
        /// start, centre or end on it as `align` says, `valign` defaults
        /// to baseline.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        curve: Option<String>,
        /// With `curve`: move the text on along it (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        curve_offset: Option<f32>,
    },
    /// Adds a curve object: Bezier, poly and NURBS splines
    /// (`meshforge::curve`). It has no faces: `curve_to_mesh` makes a mesh
    /// of it, `curve_deform` modifiers and `create_text` follow it.
    CurveCreate {
        /// The splines, each `{points, type?, cyclic?, ...}`.
        splines: Vec<SplineArg>,
        /// Object name. Default `curve`, made unique.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Segments per span for splines without their own (default 12).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resolution: Option<u32>,
        /// A 2D curve in the XY plane whose closed splines can be filled
        /// (default false).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        flat: bool,
        /// How frames turn along it (default `minimum`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        twist: Option<crate::curve::TwistMode>,
    },
    /// Changes a curve object in place: its points, splines or settings.
    CurveEdit {
        /// Curve object.
        object: String,
        /// Replaces every spline.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        splines: Option<Vec<SplineArg>>,
        /// The spline `points` and the settings apply to (default: points
        /// on spline 0, settings on every spline).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        spline: Option<u32>,
        /// Point changes, each `{index, position?, offset?, ...}`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        points: Option<Vec<CurvePointArg>>,
        /// Join the end to the start.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cyclic: Option<bool>,
        /// NURBS order.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        order: Option<u32>,
        /// NURBS: reach the end points.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        endpoint: Option<bool>,
        /// Segments per span.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resolution: Option<u32>,
        /// Make it 2D (or 3D again).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        flat: Option<bool>,
        /// How frames turn.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        twist: Option<crate::curve::TwistMode>,
        /// Move every point (after the other changes).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        translate: Option<[f32; 3]>,
    },
    /// Adds a mesh object made of a curve object: bevelled, extruded, or
    /// filled. The curve stays.
    CurveToMesh {
        /// Curve object.
        object: String,
        /// Name of the mesh. Default `<object>_mesh`, made unique.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Radius of the round bevel (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bevel_depth: Option<f32>,
        /// Roundness: a tube has `2 (bevel_resolution + 2)` sides (default 4).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bevel_resolution: Option<u32>,
        /// Half height of a ribbon along the curve's up (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        extrude: Option<f32>,
        /// Filled outlines: move them outwards (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset: Option<f32>,
        /// Closed cross-section `[[right, up], ...]`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<Vec<[f32; 2]>>,
        /// A curve object as cross-section (x right, y up).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile_object: Option<String>,
        /// A curve object whose height y over x scales the section along
        /// the curve.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        taper: Option<String>,
        /// How taper and point radii combine (default `override`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        taper_mode: Option<crate::curve::TaperMode>,
        /// Close the ends (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caps: Option<bool>,
        /// Which sides of a flat curve's closed splines to fill (default
        /// `both`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill: Option<crate::curve::Fill>,
    },
    /// Loads a TrueType (`glyf` outlines) font for `create_text`. Fonts live in
    /// the session (not in the undo history).
    LoadFont {
        /// Name to use in `create_text`'s `font` (default `font`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// The `.ttf` / `.otf` bytes, base64.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data: Option<String>,
        /// A file path: read by the meshforge CLI, which sends `data`
        /// instead (the library and wasm need `data`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    /// Adds a named skeleton from joints (head positions, parents first).
    /// A leaf joint with a `tail` gets a `<name>_end` tip joint there.
    CreateSkeleton {
        /// Skeleton name (must be new).
        name: String,
        /// Joints, parents before children.
        joints: Vec<JointArg>,
    },
    /// Automatic skin weights (bone heat) for objects against a skeleton:
    /// one in the session (`skeleton`) or a new one from inline `joints`.
    /// The objects are weighted together and bound to the skeleton.
    AutoWeights {
        /// Objects to weight (solved together: a body and its parts).
        objects: Vec<String>,
        /// Skeleton name: an existing one (e.g. from `import_gltf`), or the
        /// name of the new one when `joints` is given (default `skeleton`).
        /// Without `joints` it may be omitted when the session has exactly
        /// one skeleton.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skeleton: Option<String>,
        /// Inline joints: makes a new skeleton (as `create_skeleton`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        joints: Option<Vec<JointArg>>,
        /// `default`, `correctives_runtime` for engines that apply
        /// pose-driven corrective shapes, or `hlab` (the pre-0.4 default).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<WeightsProfile>,
        /// `heat` (default) or `correctives` (wider shoulder falloff, for
        /// bodies that ship shoulder corrective shapes).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shoulder_style: Option<ShoulderStyleArg>,
    },
    /// Copies skin weights from a skinned object onto another object (a
    /// garment, a prop, an edited copy), binding it to the same skeleton.
    TransferWeights {
        /// The object to weight.
        object: String,
        /// The skinned source object.
        from: String,
        /// Joint name prefixes the result must not use (e.g. `hair_`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exclude_joints: Option<Vec<String>>,
    },
    /// Moves the object's vertices (all, or those `select` picks) onto the
    /// surface of `target`, plus `offset` along the target's normal. Keeps
    /// topology. For fitting garments and hair onto a body.
    Shrinkwrap {
        /// The object to wrap (a garment).
        object: String,
        /// The surface to wrap onto (a body).
        target: String,
        /// Distance kept from the target surface, along its normal
        /// (default 0; negative goes inside).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset: Option<f32>,
        /// Wrap only these faces' vertices (default: the whole object; the
        /// current selection is not used).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        select: Option<Selector>,
        /// How each vertex finds its place (default `nearest`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<WrapModeArg>,
        /// Relaxation passes after wrapping (default 0, at most 100).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        smooth: Option<u32>,
    },
    /// Moves (and optionally turns) the whole object so its anchor point
    /// sits on the closest point of `target`'s surface. For placing parts:
    /// hair clumps, buttons, eyes.
    SnapToSurface {
        /// The part to place.
        object: String,
        /// The surface to place it on.
        target: String,
        /// The object's point that lands on the surface (default `min_y`:
        /// the centre of its bounding box's bottom).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        anchor: Option<Anchor>,
        /// Also turn the object about the anchor so `axis` points along the
        /// surface normal (default false: move only).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        align_normal: Option<bool>,
        /// The object's axis that `align_normal` turns onto the normal
        /// (default `y`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        axis: Option<Axis>,
        /// Distance from the surface along its normal (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset: Option<f32>,
    },
    /// Reports where `object` (a garment) and `against` (a body) pass
    /// through each other. Changes nothing; not recorded in undo history.
    CheckPokeThrough {
        /// The garment.
        object: String,
        /// The body (closed).
        against: String,
        /// Garment vertices closer than this to the body count too
        /// (default 0: only vertices inside it).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clearance: Option<f32>,
        /// Samples listed of each kind (default 5, at most 64).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<usize>,
    },
    /// Drops `object` (and `with`) along `direction` (default straight
    /// down) until it rests on `on`: with `contact` `full` (default) its
    /// base reaches the lowest ground under its footprint, so no corner
    /// floats; `first` stops at the first touch (a deck across two banks).
    /// `sink` pushes it further in.
    Place {
        /// The object to move.
        object: String,
        /// The surface(s) to rest on: one object name or several.
        on: NameList,
        /// `[x, z]` for the centre of `object`'s box before dropping
        /// (default: where it is). Only with a vertical direction.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<[f32; 2]>,
        /// How far to push it in past the contact (default 0; houses on
        /// terrain want a few cm; negative leaves a gap).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sink: Option<f32>,
        /// Also tilt it so its up side follows the surface normal under its
        /// footprint (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        align_normal: Option<bool>,
        /// Direction to drop along (default `[0, -1, 0]`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction: Option<[f32; 3]>,
        /// `full` (default) or `first`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        contact: Option<PlaceContact>,
        /// More objects moved (and tilted) the same way: rails on a deck.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        with: Option<Vec<String>>,
    },
    /// Moves `object` (and `with`) along one axis so a side (or the centre)
    /// of its box lines up with a side (or the centre) of `to`'s box.
    Align {
        /// The object to move.
        object: String,
        /// The object to line up with (does not move).
        to: String,
        /// The axis to move along.
        axis: Axis,
        /// `object`'s box anchor: `min`, `center` (default) or `max`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<BoxAnchor>,
        /// `to`'s box anchor (default: the same as `mode`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_mode: Option<BoxAnchor>,
        /// Extra distance along the axis after lining up (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset: Option<f32>,
        /// More objects moved by the same amount.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        with: Option<Vec<String>>,
    },
    /// Read-only contact lint: which objects touch, overlap or float. Fails
    /// with `check_failed` when `require` is not met.
    CheckContacts {
        /// `"*"` (default: every object) or object names.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        objects: Option<NameList>,
        /// The ground object (terrain); default: the plane y = 0.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ground: Option<String>,
        /// Surfaces closer than this touch (default 0.002).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tolerance: Option<f32>,
        /// Most floating or intersecting objects allowed; more fails.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        require: Option<ContactRequire>,
        /// Pairs listed (default 64, at most 1024; counts cover all).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<usize>,
    },
    /// Poses a skinned object: rotations per joint, stored on the object
    /// (non-destructive: the bind mesh and its skin are unchanged). Preview
    /// and `query` show the posed mesh (linear blend skinning); `export_glb`
    /// writes the bind mesh and skin, and with `pose_clip` the pose as a
    /// one-key animation.
    Pose {
        /// The skinned object (or give `skeleton`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        object: Option<String>,
        /// Instead of `object`: pose every object bound to this skeleton
        /// (a body and its clothes) in one undo step.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skeleton: Option<String>,
        /// Joint name -> `[rx, ry, rz]`: Euler angles applied about X, then
        /// Y, then Z, in the joint's own bind frame (for `create_skeleton`
        /// joints: the world axes), on top of its bind pose; children
        /// follow. Joints not named stay in bind pose.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rotations: Option<std::collections::BTreeMap<String, [f32; 3]>>,
        /// Angles in degrees (default true); false = radians.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        degrees: Option<bool>,
        /// Keep the joints already posed and set only these (default false:
        /// the rotations replace the whole pose).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        merge: Option<bool>,
        /// Back to the bind pose (no rotations allowed with it).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reset: Option<bool>,
    },
    /// Scales each vertex's skin weights to sum to 1, keeping `lock`ed
    /// joints as they are (Blender's Normalize All).
    WeightsNormalize {
        /// The skinned object.
        object: String,
        /// Joints whose weights stay as they are.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lock: Option<Vec<String>>,
        /// Only these vertices (default: every vertex).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        select: Option<Selector>,
    },
    /// Keeps each vertex's `limit` largest influences (Blender's Limit
    /// Total), then renormalizes.
    WeightsLimit {
        /// The skinned object.
        object: String,
        /// Influences kept per vertex, 1..=8 (default 4, what glTF holds).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        /// Scale each vertex's weights to sum to 1 afterwards (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        normalize: Option<bool>,
        /// Only these vertices (default: every vertex).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        select: Option<Selector>,
    },
    /// Removes weights at or below `threshold` (Blender's Clean).
    WeightsClean {
        /// The object.
        object: String,
        /// Weights at or below this go, 0..=1.
        threshold: f32,
        /// A vertex that would lose every influence keeps its largest
        /// (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keep_single: Option<bool>,
        /// Only this group (a joint, or a weight layer); default every joint.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<String>,
        /// Scale each vertex's weights to sum to 1 afterwards (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        normalize: Option<bool>,
        /// Only these vertices (default: every vertex).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        select: Option<Selector>,
    },
    /// Levels, invert and quantize, in that order.
    WeightsAdjust {
        /// The object.
        object: String,
        /// Only this group (a joint, or a weight layer); default every joint.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<String>,
        /// Levels: added to each weight, -1..=1 (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset: Option<f32>,
        /// Levels: multiplies the sum, 0..=1000 (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gain: Option<f32>,
        /// `1 - weight` (needs `group`; default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        invert: Option<bool>,
        /// Quantize to this many steps, 1..=1000.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        steps: Option<u32>,
        /// Scale each vertex's weights to sum to 1 afterwards (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        normalize: Option<bool>,
        /// Only these vertices (default: every vertex).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        select: Option<Selector>,
    },
    /// Mirrors weights across a plane, left joints becoming right ones.
    WeightsMirror {
        /// The object.
        object: String,
        /// The mirror plane's normal, through the origin (default x).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        axis: Option<Axis>,
        /// Copy this side to the other; default: the sides swap.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<MirrorSideArg>,
        /// Only this weight layer; default every joint.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<String>,
        /// How far off its mirrored position a vertex may be (default 1e-4).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tolerance: Option<f32>,
        /// Only these vertices are written (default: every vertex).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        select: Option<Selector>,
    },
    /// Blends each vertex's weights towards the mean of its edge
    /// neighbours' (Blender's Smooth on vertex groups).
    WeightsSmooth {
        /// The object.
        object: String,
        /// Only this group (a joint, or a weight layer); default every joint.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<String>,
        /// How far each pass moves towards the neighbour mean, 0..=1
        /// (default 0.5).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        factor: Option<f32>,
        /// Passes, 1..=1000 (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repeat: Option<u32>,
        /// Only these vertices change (default: every vertex).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        select: Option<Selector>,
    },
    /// Adds a weight layer: a vertex group no joint deforms (a mask for
    /// hair, cloth or a smooth), every weight 0.
    VertexGroupAdd {
        /// The object.
        object: String,
        /// The new group's name.
        group: String,
    },
    /// Renames a weight layer.
    VertexGroupRename {
        /// The object.
        object: String,
        /// The weight layer.
        group: String,
        /// Its new name.
        to: String,
    },
    /// Removes a group: a weight layer, or a joint's weights on this object.
    VertexGroupRemove {
        /// The object.
        object: String,
        /// The group (a weight layer, or a joint).
        group: String,
    },
    /// Sets a group's weight on vertices (Blender's Assign).
    VertexGroupAssign {
        /// The object.
        object: String,
        /// A joint of the object's skeleton, or a weight layer.
        group: String,
        /// The weight, 0..=1 (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        weight: Option<f32>,
        /// `replace` (default), `add` or `subtract`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<AssignModeArg>,
        /// These vertices (default: every vertex).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        select: Option<Selector>,
        /// Bind an unskinned object to this skeleton first.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skeleton: Option<String>,
    },
    /// Removes vertices from a group, or from every group (Blender's
    /// Remove from group).
    VertexGroupRemoveFrom {
        /// The object.
        object: String,
        /// The group (a joint, or a weight layer).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<String>,
        /// Every joint instead of `group`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        all: Option<bool>,
        /// These vertices (default: every vertex).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        select: Option<Selector>,
    },
    /// Adds a shape key (morph target) to an object: a copy of the basis
    /// (`from` `basis`, the default), the current blend (`mix`), or the
    /// shape of another object with the same vertices (`from_object`).
    ShapeKeyAdd {
        /// Object name.
        object: String,
        /// Key name (unique on the object).
        name: String,
        /// `basis` (offsets 0, default) or `mix` (the current blend).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<ShapeKeySource>,
        /// Instead of `from`: this object's positions become the key (same
        /// vertex count and order; e.g. a duplicate you edited).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_object: Option<String>,
        /// Weight (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<f32>,
        /// Key this one is relative to (default: the basis).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        relative_to: Option<String>,
        /// Smallest value (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        slider_min: Option<f32>,
        /// Largest value (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        slider_max: Option<f32>,
    },
    /// Changes a shape key's settings: value, relative key, slider range,
    /// mute, name.
    ShapeKeySet {
        /// Object name.
        object: String,
        /// Key name.
        name: String,
        /// Weight (clamped to the slider range).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<f32>,
        /// Key this one is relative to; `""` = the basis.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        relative_to: Option<String>,
        /// Smallest value.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        slider_min: Option<f32>,
        /// Largest value.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        slider_max: Option<f32>,
        /// Leave the key out of the blend.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mute: Option<bool>,
        /// New name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rename: Option<String>,
    },
    /// Bakes shape keys into the mesh: without `name`, the current blend
    /// becomes the basis and every key is removed; with `name`, that key's
    /// change (key minus its relative key, at value 1) is added to the
    /// basis and the key removed.
    ShapeKeyApply {
        /// Object name.
        object: String,
        /// Key to apply (default: the whole blend).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// Removes a shape key (or all), leaving the basis as it is.
    ShapeKeyRemove {
        /// Object name.
        object: String,
        /// Key to remove.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Remove every key.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        all: Option<bool>,
    },
    /// Mirrors a shape key across an axis plane through the origin: each
    /// vertex takes the offset of the vertex at its mirrored basis position
    /// (matched within `tolerance`), with the axis component negated.
    ShapeKeyMirror {
        /// Object name.
        object: String,
        /// Key to mirror.
        name: String,
        /// Plane `axis = 0` (default x).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        axis: Option<Axis>,
        /// Largest distance between a vertex's mirrored position and its
        /// partner, absolute in scene units, not scaled by the object
        /// (default 1e-4).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tolerance: Option<f32>,
        /// Write the mirrored key as a new key with this name (default:
        /// mirror in place).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        new_name: Option<String>,
    },
    /// Sets keyframes in an action (created on first use): joint
    /// transforms (pose space), shape-key weights and an object transform
    /// at one time or frame.
    Keyframe {
        /// Action name.
        action: String,
        /// Object whose shape keys or transform are keyed, or whose
        /// skeleton's joints are.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        object: Option<String>,
        /// Skeleton whose joints are keyed (instead of an object's).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skeleton: Option<String>,
        /// Time in seconds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        time: Option<f32>,
        /// Frame (time = frame / fps).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        frame: Option<f32>,
        /// Frames per second of a new action (default 24).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fps: Option<f32>,
        /// Interpolation of new channels (default linear).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        interpolation: Option<InterpolationArg>,
        /// Joint name -> transform in the joint's bind frame on top of its
        /// bind: translation, rotation (quaternion) or euler, scale.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        joints: Option<std::collections::BTreeMap<String, TrsArg>>,
        /// Shape key name -> weight.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shape_keys: Option<std::collections::BTreeMap<String, f32>>,
        /// The object's transform on top of its mesh.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transform: Option<TrsArg>,
        /// Delete the named channels' keys at this time instead.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remove: Option<bool>,
    },
    /// Samples an action at a time and poses what it drives: joints of
    /// every object bound to an animated skeleton, shape-key values and
    /// object transforms.
    SampleAction {
        /// Action name.
        action: String,
        /// Time in seconds (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        time: Option<f32>,
        /// Frame (time = frame / the action's fps).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        frame: Option<f32>,
    },
    /// Deletes an action.
    DeleteAction {
        /// Action name.
        action: String,
    },
    /// Puts a constraint on a joint of a skinned object (or of every object
    /// bound to a skeleton): copy, limit, track, stretch, child_of or
    /// inverse kinematics, run on top of the pose.
    ConstraintAdd {
        /// The skinned object.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        object: Option<String>,
        /// Instead of `object`: every object bound to this skeleton.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skeleton: Option<String>,
        /// The joint it moves (`ik`: the one that reaches the target).
        joint: String,
        /// Type and settings.
        constraint: ConstraintArg,
        /// Name (default `<type>_<joint>`, made unique).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Position in the object's list (default last); a joint's
        /// constraints run in list order.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<u32>,
    },
    /// Changes some settings of a constraint, its name or its place.
    ConstraintSet {
        /// The skinned object.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        object: Option<String>,
        /// Instead of `object`: every object bound to this skeleton.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skeleton: Option<String>,
        /// The constraint.
        name: String,
        /// Settings to change; the rest stay.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        set: Option<ConstraintArg>,
        /// New name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rename: Option<String>,
        /// New position in the list.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<u32>,
    },
    /// Removes a constraint, or all of them.
    ConstraintRemove {
        /// The skinned object.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        object: Option<String>,
        /// Instead of `object`: every object bound to this skeleton.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skeleton: Option<String>,
        /// The constraint.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Every constraint.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        all: Option<bool>,
    },
    /// Samples the constrained joints over a frame range into a plain
    /// keyframed action, which exports to glTF.
    ConstraintBake {
        /// The skinned object.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        object: Option<String>,
        /// Instead of `object`: every object bound to this skeleton.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skeleton: Option<String>,
        /// Name of the action to write.
        action: String,
        /// Action the constraints run on (default: the pose now).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
        /// First frame (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start: Option<f32>,
        /// Last frame (default: `from`'s last key).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        end: Option<f32>,
        /// Frames between keys (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<f32>,
        /// Frames per second (default: `from`'s, else 24).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fps: Option<f32>,
        /// Take the constraints off afterwards (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remove: Option<bool>,
    },
    /// Simulates the object as cloth (XPBD) falling under gravity onto
    /// static colliders, with `pin` vertices held in place, for `frames`
    /// frames or until it comes to rest; keeps the settled shape (vertices
    /// move, topology stays). Units: metres, kilograms, seconds.
    ClothSimulate {
        /// The cloth (a sheet, a garment).
        object: String,
        /// Objects the cloth collides with (static: a body, a table, a
        /// sphere). Their evaluated meshes (modifiers applied) are used.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        colliders: Option<Vec<String>>,
        /// Vertices held in place (faces pick their vertices), e.g.
        /// `{"tag":"top"}` or `{"vertices":[0,40]}`; default none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pin: Option<Selector>,
        /// Frames to simulate (default 120 = 5 s at 24 fps): the most when
        /// `until_rest`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        frames: Option<u32>,
        /// Stop as soon as the cloth is at rest (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        until_rest: Option<bool>,
        /// Fabric preset (`cotton`, `silk`, `denim`, `leather`, `rubber`,
        /// `wool`; Blender's presets measured and matched): sets density,
        /// stretch, shear, bend and damping; the fields below override it.
        /// Without one the solver's defaults apply.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preset: Option<ClothMaterial>,
        /// The older name of `preset` (give one of the two).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        material: Option<ClothMaterial>,
        /// Mass per area (kg/m²).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        density: Option<f32>,
        /// Stretch stiffness (N/m).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stretch: Option<f32>,
        /// Shear stiffness (N/m).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shear: Option<f32>,
        /// Bending stiffness (N·m).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bend: Option<f32>,
        /// Velocity damping (1/s, default 1 or the preset's).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        damping: Option<f32>,
        /// Distance kept from colliders (m, default 0.005).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thickness: Option<f32>,
        /// Friction coefficient against colliders (default 0.5).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        friction: Option<f32>,
        /// Self-collision (default false, opt-in; up to about 2.4x the
        /// time where the cloth moves unevenly).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        self_collision: Option<bool>,
        /// Which pairs self-collision leaves out (default `rings`; `rest`:
        /// creases held apart, slower).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        self_exclusion: Option<ClothSelfExclusion>,
        /// Gravity (m/s², default `[0, -9.81, 0]`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gravity: Option<[f32; 3]>,
        /// Frames per second (default 24).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fps: Option<f32>,
        /// Solver substeps per frame (default 32; more = stiffer, slower).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        substeps: Option<u32>,
        /// The cloth's look after the simulation: subdivision and thickness
        /// as `subdivide` and `solidify` modifiers at the end of the stack
        /// (replacing trailing ones). The simulation is unchanged.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        look: Option<ClothLookArg>,
        /// Colliders that move while the cloth simulates (a walking body):
        /// keyframes of a skeleton pose and/or a rigid turn and move per
        /// collider, interpolated linearly to every frame. The collider
        /// objects themselves are not changed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        collider_motion: Option<Vec<ColliderMotion>>,
        /// A collider (in `colliders`) the `pin` vertices are bound to: each
        /// pinned vertex keeps its place on that surface (its closest
        /// point at frame 0 and its offset from it) as the collider moves,
        /// like a waistband or a collar. Default: pins stay where they are.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pin_to: Option<String>,
        /// Colliders (in `colliders`) made of separate closed shells that
        /// overlap, like a dress form with arms: each collides as the union
        /// of its shells (the parts buried in another shell are skipped, so
        /// a point in the torso by the armpit is inside). Static colliders
        /// only (not with `collider_motion` or `pin_to`); at most 64 shells.
        /// Default: none (every face is surface).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        union_colliders: Option<Vec<String>>,
        /// Stiffer or softer parts of the cloth (a cap's interfaced front
        /// panels): per region, a selector and multipliers of `bend` and of
        /// `stretch` and `shear` for its vertices. Later regions win where
        /// they overlap.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        regions: Option<Vec<ClothRegion>>,
        /// Constraint iterations per substep (default 1; stiff cloth:
        /// more iterations at fewer substeps).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        solver_iterations: Option<u32>,
        /// Shape-matching stiffness of the whole cloth (1/s²; default 0,
        /// off; the stiff presets set it): the cloth holds its modelled
        /// shape (a hat's brim, a cap's crown) with few substeps (8 in the
        /// measured caps).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shape_stiffness: Option<f32>,
        /// Radius of the smallest shape-matching clusters (m; default 4
        /// mean edges).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shape_radius: Option<f32>,
        /// Shape-matching cluster sizes, each 3x the last (default 3).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shape_levels: Option<u32>,
        /// An object with the cloth's topology (the same vertex slots and
        /// faces) whose shape is the cloth's rest: its edge lengths and
        /// areas (unless `rest_from_pattern`) and, by default, its bending
        /// angles. The cloth starts where it is.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rest_object: Option<String>,
        /// Rest at the cloth's flat sewing pattern: its corner UVs (`uv0`)
        /// are pattern metres (as `garment` writes them), so every edge
        /// rests at its length in its panel and, by default, flat; seams
        /// are where the UVs break.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rest_from_pattern: Option<bool>,
        /// Rest bending angles: `flat` (cut cloth; default with
        /// `rest_from_pattern`), `start` (the shape it starts in; default
        /// without a rest) or `rest_object` (its angles; default with one).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rest_bend: Option<ClothRestBend>,
        /// Rest angle across seams (degrees; with `rest_from_pattern`):
        /// positive bends towards the back of the faces (convex seen from
        /// the outside, as on a ball). Default: as `rest_bend`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seam_bend_deg: Option<f32>,
        /// Which angle picks each hinge's bending model: `target` (its
        /// rest angle; default) or `start` (isometric only where the start
        /// is flat too, so a hinge bent at the start keeps the dihedral
        /// model and bends towards its rest). Needs rest angles other than
        /// the start's: refused when the rest angles resolve to `start`
        /// (no rest, or `rest_bend: "start"`) and no `seam_bend_deg` is
        /// given.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bend_model_from: Option<ClothBendModelFrom>,
        /// Edges furthest from their rest length the reply lists (default
        /// 0: none; replies stay short unless asked).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worst_edges: Option<u32>,
        /// Count the cloth's crossing face pairs (it passing through
        /// itself) before and after the run (default false; each scan is
        /// capped and charged to the call's work budget).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        check_crossings: Option<bool>,
        /// Untangle the cloth after the run where it passes through itself
        /// (default false; charged to the call's work and memory budgets).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        untangle: Option<bool>,
        /// A target surface the cloth is pulled towards (an object: its
        /// evaluated mesh, as a collider's): each substep every vertex
        /// within `target_max_dist` is drawn towards its closest point by a
        /// critically damped spring along that direction (rate
        /// `target_strength`), before the contact pass. For settling a garment inside a fixed
        /// outside shape: its folds stay its own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_object: Option<String>,
        /// The pull's rate (1/s; default 20; 0 = off).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_strength: Option<f32>,
        /// Only vertices this close to the target are pulled (m; default 0.05).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_max_dist: Option<f32>,
        /// Per-region multipliers of `target_strength` (default 1 everywhere).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_regions: Option<Vec<ClothTargetRegion>>,
        /// Where it runs (builds with the `gpu` feature): `cpu` (default,
        /// deterministic), `gpu` (any adapter, software ones included) or
        /// `auto` (the GPU only on real hardware and a big enough cloth).
        /// Any GPU failure falls back to the CPU with a warning; the reply's
        /// `cloth.backend` says which ran and why.
        #[cfg(feature = "gpu")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        backend: Option<ComputeBackend>,
    },
    /// Adds a hair object: guide strands grown straight along the normal
    /// of a mesh `object` (Blender's Generate Hair Curves). Roots are
    /// attached to the surface's triangles.
    HairGenerate {
        /// The surface mesh.
        object: String,
        /// New object name (default `hair`, made unique).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Exact strand count (default 1000 when `density` is not given).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        count: Option<u32>,
        /// Strands per square unit of surface (instead of `count`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        density: Option<f32>,
        /// Random seed (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<u32>,
        /// Strand length (default 0.1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        length: Option<f32>,
        /// Random shortening, 0..=1 (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        length_random: Option<f32>,
        /// Points per strand, 2..=1024 (default 8).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        points: Option<u32>,
        /// Length map: a vertex group of the surface (vertex float layer or
        /// bone weights) scaling each strand's length at its root.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        length_group: Option<String>,
        /// Grow only from these faces of the surface.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Grow only from faces carrying this tag.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tag: Option<String>,
        /// Grow only from the surface's selected faces (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selected: Option<bool>,
        /// Density weight per vertex: a vertex float layer of this name, or
        /// a bone of the surface's skeleton (its skin weights), like a
        /// Blender vertex group.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertex_group: Option<String>,
        /// Density map: an image sampled at each root's UV; a root is kept
        /// with probability equal to the value (seeded, before
        /// `min_distance`), so `count` is the number before the map.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        density_texture: Option<TextureMaskArg>,
        /// Length map: an image sampled at each root's UV scaling the
        /// strand's length (with `length_group`, both apply).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        length_texture: Option<TextureMaskArg>,
        /// Minimum distance between roots (default 0: none); closer roots
        /// are dropped, so fewer than `count` may remain.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_distance: Option<f32>,
        /// Strand radius at the root, written to glTF as `_RADIUS`
        /// (default 0.0005).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        radius: Option<f32>,
        /// Strand radius at the tip (default 0: a taper to a point).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tip_radius: Option<f32>,
    },
    /// Adds a hair object of child strands interpolated from a guide hair
    /// object (Blender's Interpolate Hair Curves), rooted on the guides'
    /// surface.
    HairInterpolate {
        /// The guide hair object.
        object: String,
        /// New object name (default `<object>_children`, made unique).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Exact child count (default 10 per guide when `density` is not
        /// given).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        count: Option<u32>,
        /// Children per square unit of surface (instead of `count`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        density: Option<f32>,
        /// Random seed (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<u32>,
        /// Guides blended per child, 1..=31 (default 4).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        guides: Option<u32>,
        /// Points per child (default: the guides').
        #[serde(default, skip_serializing_if = "Option::is_none")]
        points: Option<u32>,
        /// Turn guide shapes to the surface normal at each child (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        follow_normal: Option<bool>,
        /// Use only guides on the child's own mesh island (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        part_by_islands: Option<bool>,
        /// Grow only from these faces of the surface.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Grow only from faces carrying this tag.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tag: Option<String>,
        /// Grow only from the surface's selected faces (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selected: Option<bool>,
        /// Density weight per vertex: a vertex float layer of this name, or
        /// a bone of the surface's skeleton (its skin weights), like a
        /// Blender vertex group.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertex_group: Option<String>,
        /// Density map: an image sampled at each root's UV; a root is kept
        /// with probability equal to the value (seeded, before
        /// `min_distance`), so `count` is the number before the map.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        density_texture: Option<TextureMaskArg>,
        /// Minimum distance between roots (default 0: none); closer roots
        /// are dropped, so fewer than `count` may remain.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_distance: Option<f32>,
        /// Strand radius at the root, written to glTF as `_RADIUS`
        /// (default 0.0005).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        radius: Option<f32>,
        /// Strand radius at the tip (default 0: a taper to a point).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tip_radius: Option<f32>,
    },
    /// Cuts or grows the strands of a hair object to a length (Blender's Trim Hair Curves); shape kept up to the cut.
    HairTrim {
        /// The hair object.
        object: String,
        /// New length (replace).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        length: Option<f32>,
        /// Scale lengths by this (when no length; default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        factor: Option<f32>,
        /// Random shortening 0..=1 (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        random: Option<f32>,
        /// Seed (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<u32>,
        /// Only strands rooted on these faces of the surface.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Only strands rooted on faces with this tag.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tag: Option<String>,
        /// Only strands rooted on the surface's selected faces.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selected: Option<bool>,
        /// Strength per strand from a vertex group of the surface (a vertex
        /// float layer or a bone's skin weights) at the root.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertex_group: Option<String>,
        /// Strength per strand from an image sampled at the root's UV
        /// (multiplies the other masks).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        texture: Option<TextureMaskArg>,
    },
    /// Smooths the strands of a hair object (Blender's Smooth Hair Curves).
    HairSmooth {
        /// The hair object.
        object: String,
        /// Blend 0..=1 (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        amount: Option<f32>,
        /// Passes (default 10).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        iterations: Option<u32>,
        /// Step per pass 0..=1 (default 0.5).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        weight: Option<f32>,
        /// Keep tips in place (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lock_tips: Option<bool>,
        /// Keep segment lengths (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preserve_length: Option<bool>,
        /// Only strands rooted on these faces of the surface.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Only strands rooted on faces with this tag.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tag: Option<String>,
        /// Only strands rooted on the surface's selected faces.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selected: Option<bool>,
        /// Strength per strand from a vertex group of the surface (a vertex
        /// float layer or a bone's skin weights) at the root.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertex_group: Option<String>,
        /// Strength per strand from an image sampled at the root's UV
        /// (multiplies the other masks).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        texture: Option<TextureMaskArg>,
    },
    /// Straightens the strands of a hair object (Blender's Straighten Hair Curves).
    HairStraighten {
        /// The hair object.
        object: String,
        /// -1..=1 (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        amount: Option<f32>,
        /// Shape profile -1..=1 (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shape: Option<f32>,
        /// Keep segment lengths (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preserve_length: Option<bool>,
        /// `root` (default, as Blender) or `line`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<StraightenArg>,
        /// Only strands rooted on these faces of the surface.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Only strands rooted on faces with this tag.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tag: Option<String>,
        /// Only strands rooted on the surface's selected faces.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selected: Option<bool>,
        /// Strength per strand from a vertex group of the surface (a vertex
        /// float layer or a bone's skin weights) at the root.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertex_group: Option<String>,
        /// Strength per strand from an image sampled at the root's UV
        /// (multiplies the other masks).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        texture: Option<TextureMaskArg>,
    },
    /// Pulls strands together onto clump centres (Blender's Clump Hair Curves): children onto their guides.
    HairClump {
        /// The hair object.
        object: String,
        /// Hair object whose strands are the centres (default: the guides the children came from).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        guides: Option<String>,
        /// Instead of guides: pick centres among the strands themselves, one
        /// per this distance (Blender's guide distance).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        guide_distance: Option<f32>,
        /// Pull at the tip 0..=1 (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        factor: Option<f32>,
        /// Profile -5..=5 (default 0.5).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shape: Option<f32>,
        /// Spread kept at the tips (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tip_spread: Option<f32>,
        /// Seed (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<u32>,
        /// Keep segment lengths (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preserve_length: Option<bool>,
        /// Only strands rooted on these faces of the surface.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Only strands rooted on faces with this tag.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tag: Option<String>,
        /// Only strands rooted on the surface's selected faces.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selected: Option<bool>,
        /// Strength per strand from a vertex group of the surface (a vertex
        /// float layer or a bone's skin weights) at the root.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertex_group: Option<String>,
        /// Strength per strand from an image sampled at the root's UV
        /// (multiplies the other masks).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        texture: Option<TextureMaskArg>,
    },
    /// Random offsets growing toward the tips (Blender's Frizz Hair Curves).
    HairFrizz {
        /// The hair object.
        object: String,
        /// Offset at the tip (default 0.01).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        distance: Option<f32>,
        /// Profile -5..=5 (default 0.5).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shape: Option<f32>,
        /// Wandering strands (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cumulative: Option<bool>,
        /// Seed (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<u32>,
        /// Keep segment lengths (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preserve_length: Option<bool>,
        /// Only strands rooted on these faces of the surface.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Only strands rooted on faces with this tag.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tag: Option<String>,
        /// Only strands rooted on the surface's selected faces.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selected: Option<bool>,
        /// Strength per strand from a vertex group of the surface (a vertex
        /// float layer or a bone's skin weights) at the root.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertex_group: Option<String>,
        /// Strength per strand from an image sampled at the root's UV
        /// (multiplies the other masks).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        texture: Option<TextureMaskArg>,
    },
    /// Coils strands into helices (Blender's Curl Hair Curves).
    HairCurl {
        /// The hair object.
        object: String,
        /// Helix radius (default 0.01).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        radius: Option<f32>,
        /// Blender's Frequency: 3 x frequency turns per unit length (default 10).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        frequency: Option<f32>,
        /// Arc fraction where the curl reaches full radius 0..=1 (default 0.1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start: Option<f32>,
        /// Strength 0..=1 (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        factor: Option<f32>,
        /// Radius multiplier at the root end (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        factor_start: Option<f32>,
        /// Radius multiplier at the tip end (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        factor_end: Option<f32>,
        /// Points inserted per segment first (default 1, at most 64); a
        /// strand of m points gets (m - 1) x (subdivision + 1) + 1, at most
        /// 1024.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subdivision: Option<u32>,
        /// Guides at least this far apart; strands take their guide's curl
        /// (default: every strand curls around its own line).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        guide_distance: Option<f32>,
        /// Random phase per guide, fraction of a turn 0..=1 (default 0.25).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        random_offset: Option<f32>,
        /// Seed (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<u32>,
        /// Only strands rooted on these faces of the surface.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Only strands rooted on faces with this tag.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tag: Option<String>,
        /// Only strands rooted on the surface's selected faces.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selected: Option<bool>,
        /// Strength per strand from a vertex group of the surface (a vertex
        /// float layer or a bone's skin weights) at the root.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertex_group: Option<String>,
        /// Strength per strand from an image sampled at the root's UV
        /// (multiplies the other masks).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        texture: Option<TextureMaskArg>,
    },
    /// Combs strands along a direction or a direction field (Blender's comb brush, headless); lengths kept.
    HairComb {
        /// The hair object.
        object: String,
        /// Direction for all strands (default [0,-1,0]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction: Option<[f32; 3]>,
        /// Instead of direction: a vertex vector layer of the surface, sampled at each root.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field: Option<String>,
        /// Instead of direction: a flow map, an image in the surface's UV
        /// layout (red along +u, green up the image, 0.5 = none).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction_texture: Option<FlowTextureArg>,
        /// 0..=1 (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        amount: Option<f32>,
        /// Lift off the surface 0..=1 (default 0.2).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lift: Option<f32>,
        /// Profile -5..=5 (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shape: Option<f32>,
        /// Only strands rooted on these faces of the surface.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Only strands rooted on faces with this tag.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tag: Option<String>,
        /// Only strands rooted on the surface's selected faces.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selected: Option<bool>,
        /// Strength per strand from a vertex group of the surface (a vertex
        /// float layer or a bone's skin weights) at the root.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertex_group: Option<String>,
        /// Strength per strand from an image sampled at the root's UV
        /// (multiplies the other masks).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        texture: Option<TextureMaskArg>,
    },
    /// Sets per-strand width and colour attributes of a hair object (width taper, melanin, redness, colour), with optional seeded variation.
    HairSetAttributes {
        /// The hair object.
        object: String,
        /// Root radius.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        radius: Option<f32>,
        /// Tip radius.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tip_radius: Option<f32>,
        /// Eumelanin 0..=1.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        melanin: Option<f32>,
        /// Pheomelanin share 0..=1.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        melanin_redness: Option<f32>,
        /// Linear RGB override 0..=1.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<[f32; 3]>,
        /// Remove the colour override (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clear_color: Option<bool>,
        /// Random +- spread of melanin per strand (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        melanin_variation: Option<f32>,
        /// Random +- spread of redness per strand (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        redness_variation: Option<f32>,
        /// Seed (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<u32>,
        /// Only strands rooted on these faces of the surface.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Only strands rooted on faces with this tag.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tag: Option<String>,
        /// Only strands rooted on the surface's selected faces.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selected: Option<bool>,
        /// Strength per strand from a vertex group of the surface (a vertex
        /// float layer or a bone's skin weights) at the root.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertex_group: Option<String>,
        /// Strength per strand from an image sampled at the root's UV
        /// (multiplies the other masks).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        texture: Option<TextureMaskArg>,
    },
    /// A brush stroke on a hair object (Blender's curves sculpt brushes,
    /// headless): a polyline of surface points with a radius and falloff;
    /// each strand's strength comes from its root's distance to the line.
    HairStroke {
        /// The hair object.
        object: String,
        /// `comb`, `snake_hook`, `grow_shrink`, `cut`, `pinch`, `puff`,
        /// `smooth`, `slide`, `delete`, `add`, `density` or `select`.
        brush: HairBrushArg,
        /// The stroke as positions `[[x, y, z], ...]` (1+; one point is a dab).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        points: Option<Vec<[f32; 3]>>,
        /// Instead of points: surface points `[{"face": f, "weights": [..]}]`,
        /// weights per face corner (sum 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        surface_points: Option<Vec<SurfacePointArg>>,
        /// Brush radius.
        radius: f32,
        /// `smooth` (default), `linear` or `constant`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        falloff: Option<FalloffArg>,
        /// Strength 0..=1 (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        strength: Option<f32>,
        /// comb: lift off the surface 0..=1 (default 0.2).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lift: Option<f32>,
        /// grow_shrink: length factor at full strength (default 1.5).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        factor: Option<f32>,
        /// cut: length left; add: length of new strands when there is nothing
        /// to copy (default 0.05).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        length: Option<f32>,
        /// add: strands to add (default 100).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        count: Option<u32>,
        /// add: points per new strand when there is nothing to copy (default 8).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        strand_points: Option<u32>,
        /// smooth: passes (default 5).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        iterations: Option<u32>,
        /// density: target roots per unit area.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        density: Option<f32>,
        /// Seed (add, density; default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<u32>,
        /// select: the surface's vertex group to paint (a vertex float
        /// layer; created at 0 when missing).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        paint_group: Option<String>,
        /// select: the weight painted toward, 0..=1 (default 1; 0
        /// deselects).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<f32>,
        /// Only strands rooted on these faces of the surface.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Only strands rooted on faces with this tag.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tag: Option<String>,
        /// Only strands rooted on the surface's selected faces.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selected: Option<bool>,
        /// Strength per strand from a vertex group of the surface at the
        /// root (e.g. one painted with `select`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertex_group: Option<String>,
        /// Strength per strand from an image sampled at the root's UV
        /// (multiplies the other masks).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        texture: Option<TextureMaskArg>,
    },
    /// Builds game hair cards from a hair object: its strands are clustered
    /// into card strips (one mesh object per level of detail,
    /// `<name>_lod0` finest), with atlas UVs (`uv0`, root at the top of
    /// each atlas cell), outward normals and tangents (strand direction =
    /// bitangent, for anisotropic hair shading).
    HairCards {
        /// The hair object.
        object: String,
        /// Base name of the new objects (default `<object>_cards`, made
        /// unique); level `k` is `<name>_lod<k>`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Cards per level, finest first, each at most the previous
        /// (default: three levels, strands / 25 capped at 2000, then a third
        /// and a ninth of that).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cards: Option<Vec<u32>>,
        /// Most segments per card, per level; the last value repeats
        /// (default `[10, 6, 4]`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_segments: Option<Vec<u32>>,
        /// Atlas grid `[columns, rows]` of texture cells (default `[8, 2]`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        atlas_grid: Option<[u32; 2]>,
        /// Narrowest card (default 0.002).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_width: Option<f32>,
        /// Widest card (default 0: no limit).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_width: Option<f32>,
        /// Bake card textures from the strands and give the levels one
        /// textured material (absent: no textures).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bake: Option<HairCardsBake>,
    },
    /// Fur on a mesh as shells and fins (real-time fur for short dense
    /// hair): one object `<name>` holding every shell layer (one material
    /// per layer, alpha-tested at its own cutoff, sharing one tiling fur
    /// texture) and `<name>_fins` (quads standing on the edges, a side-view
    /// fin texture).
    HairFur {
        /// The mesh to cover.
        object: String,
        /// Name of the shells object (default `<object>_fur`, made unique);
        /// the fins are `<name>_fins`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Shell layers 1..=64 (default 16).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layers: Option<u32>,
        /// Fur length (default 0.02).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        length: Option<f32>,
        /// Droop at the tips along -Y, a fraction of the length 0..=1
        /// (default 0.3).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gravity: Option<f32>,
        /// Texture repeats per unit of `uv0`, or per scene unit without
        /// UVs (default 4).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uv_scale: Option<f32>,
        /// Make the fins object (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fins: Option<bool>,
        /// Fins only on edges whose faces meet at more than this angle,
        /// degrees 0..=180 (default 0: every edge).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fin_min_angle_deg: Option<f32>,
        /// The generated fur textures.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        texture: Option<HairFurTexture>,
    },
    /// Cuts an object along a plane; optionally deletes one or both sides
    /// and fills the cut (Blender's Bisect).
    Bisect {
        /// Object name.
        object: String,
        /// A point on the plane (default the origin).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        point: Option<[f32; 3]>,
        /// Plane normal (non-zero); "outer" is the side it points to.
        normal: [f32; 3],
        /// Close the cut with faces when one side is cleared (default false).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        fill: bool,
        /// Delete the part behind the plane (default false).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        clear_inner: bool,
        /// Delete the part in front of the plane (default false).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        clear_outer: bool,
        /// Vertices this close to the plane count as on it (default 0.0001).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        threshold: Option<f32>,
    },
    /// Joins two open boundary loops, or the holes left by two face
    /// regions, with a band of faces (Blender's Bridge Edge Loops).
    Bridge {
        /// Object name.
        object: String,
        /// A vertex on each loop; default: the object's two open loops.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        loops: Option<[u32; 2]>,
        /// Faces forming two regions: deleted, then their holes bridged
        /// (a tunnel, a handle). Give loops or faces, not both.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Two open runs of border edges instead of whole loops, each given
        /// by its vertices in order: its two ends, or more to say which way
        /// round (between two given ones it takes the shorter way).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chains: Option<[Vec<u32>; 2]>,
        /// Rings added between the loops (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cuts: Option<u32>,
        /// Extra rotation of the pairing in vertices (default 0; whole
        /// loops with equal counts only).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        twist: Option<i32>,
        /// The path of the cut rings (default `linear`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        interpolation: Option<BridgeInterpolation>,
        /// How far path and surface curves swing out (default 1: circular
        /// arcs where they fit).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        smoothness: Option<f32>,
        /// Bulges the cut rings (above 0) or pinches them, as a share of
        /// their size (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<f32>,
        /// The shape of `profile` from the loops to the middle (default
        /// `smooth`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile_shape: Option<FalloffShape>,
        /// Weld the two loops (equal counts) instead of adding faces
        /// (default false).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        merge: bool,
        /// Where merged vertices go: 0 the first loop, 1 the second
        /// (default 0.5).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        merge_at: Option<f32>,
    },
    /// Closes open boundary loops with faces (Blender's Fill / Make Face).
    Fill {
        /// Object name.
        object: String,
        /// A vertex on each loop to fill; default: every open loop.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        loops: Option<Vec<u32>>,
        /// `ngon` (default: one face per loop), `triangles` or `fan`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<FillMode>,
        /// With triangles: flip towards even triangles (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        beauty: Option<bool>,
    },
    /// Fills one open loop with a grid of quads (Blender's Grid Fill).
    GridFill {
        /// Object name.
        object: String,
        /// A vertex on the loop; default: the object's only open loop.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        loop_vertex: Option<u32>,
        /// Quads along the first side (default: a quarter of the loop).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        span: Option<u32>,
        /// Rotates where the first side starts, in vertices (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset: Option<u32>,
    },
    /// Removes faces' shared edges, edges or vertices, merging the faces
    /// around them (Blender's Dissolve Faces / Edges / Vertices).
    Dissolve {
        /// Object name.
        object: String,
        /// Face ids: each connected group becomes one face.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Edges as vertex-id pairs: the faces on both sides merge.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edges: Option<Vec<[u32; 2]>>,
        /// Vertex ids: the faces around each merge without it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertices: Option<Vec<u32>>,
    },
    /// Slides edge chains or loops along the edges beside them (Blender's
    /// Edge Slide).
    EdgeSlide {
        /// Object name.
        object: String,
        /// Edges as vertex-id pairs forming chains or loops; the first
        /// pair's direction sets the sides. Default: the selection's edges
        /// (a face selection's border).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edges: Option<Vec<[u32; 2]>>,
        /// How far: 1 onto the neighbour loop on the positive side, -1 onto
        /// the other.
        factor: f32,
        /// Keep one distance to the positive neighbour loop, taking its
        /// shape (default false).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        even: bool,
        /// With even: follow the negative neighbour loop (default false).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        flipped: bool,
        /// Stop at the neighbours (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clamp: Option<bool>,
        /// The positive side is the one towards this direction (default:
        /// left of the first edge, seen from outside).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        toward: Option<[f32; 3]>,
        /// Keep UVs, colours, weights and shape keys in place on the
        /// surface (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        correct_uv: Option<bool>,
    },
    /// Slides vertices along one of their edges (Blender's Vertex Slide).
    VertexSlide {
        /// Object name.
        object: String,
        /// Vertices to slide with `toward` (default: the selection's).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertices: Option<Vec<u32>>,
        /// Instead of vertices and toward: `[vertex, end]` pairs.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edges: Option<Vec<[u32; 2]>>,
        /// Each vertex takes its edge pointing most this way.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        toward: Option<[f32; 3]>,
        /// How far along the edge: 1 is its other end.
        factor: f32,
        /// Move all the same distance: `factor` times the first vertex's
        /// edge (default false).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        even: bool,
        /// Stay on the edges (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clamp: Option<bool>,
        /// As in `edge_slide` (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        correct_uv: Option<bool>,
    },
    /// Cuts faces along a line of points: over the surface, or projected
    /// along a direction (Blender's Knife tool).
    Knife {
        /// Object name.
        object: String,
        /// The line's points. Over the surface, each is moved to the
        /// nearest surface point first; a step far round the shape may go
        /// another way drawn backwards, unless points in between lead it.
        points: Vec<[f32; 3]>,
        /// Join the last point to the first and select the faces inside
        /// (default false).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        closed: bool,
        /// Project the line along this viewing direction instead of
        /// following the surface.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction: Option<[f32; 3]>,
        /// With direction: cut hidden and back faces too (default false).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        through: bool,
        /// What happens to ends inside a face (default `trim`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ends: Option<KnifeEndsArg>,
        /// Vertices and edges this close to the line are on it (default 5
        /// millionths of the object's size).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        threshold: Option<f32>,
    },
    /// Cuts an object along another one's outline seen along a direction
    /// (Blender's Knife Project).
    KnifeProject {
        /// The object to cut.
        object: String,
        /// The object whose outline cuts: its open border, or its
        /// silhouette if it is closed. It stays.
        cutter: String,
        /// Viewing direction.
        direction: [f32; 3],
        /// Cut hidden and back faces too (default false).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        through: bool,
        /// As in `knife`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        threshold: Option<f32>,
    },
    /// Merges faces that meet at less than an angle and removes straight
    /// two-edge vertices (Blender's Limited Dissolve).
    LimitedDissolve {
        /// Object name.
        object: String,
        /// Angle limit in degrees (default 5).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        angle_deg: Option<f32>,
        /// Borders to keep (default none).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delimit: Option<Vec<DissolveDelimit>>,
    },
    /// Shades faces smooth (Blender's Shade Smooth): clears their flat
    /// flag and drops custom normals. `faces`, or `target: "selection"`;
    /// default the whole object.
    ShadeSmooth {
        /// Object name.
        object: String,
        /// Faces to shade (default: `target`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// `object` (default) or `selection` (the selected faces).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<Target>,
        /// Keep the sharp edges (default true); false clears them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keep_sharp_edges: Option<bool>,
    },
    /// Shades faces flat (Blender's Shade Flat) and drops custom normals.
    ShadeFlat {
        /// Object name.
        object: String,
        /// Faces to shade (default: `target`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// `object` (default) or `selection` (the selected faces).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<Target>,
    },
    /// Auto smooth by angle (Blender's Shade Smooth by Angle): every face
    /// smooth, edges sharper than `angle_deg` marked sharp.
    ShadeAutoSmooth {
        /// Object name.
        object: String,
        /// Threshold in degrees, 0..=180 (default 30).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        angle_deg: Option<f32>,
        /// Keep sharp edges already marked (default true); false clears
        /// them first.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keep_sharp_edges: Option<bool>,
    },
    /// Marks edges sharp (hard shading edges). Exactly one of `edges`,
    /// `select`, `from_seams` or `angle_deg`; none: the selection's edges.
    MarkSharp {
        /// Object name.
        object: String,
        /// Edges, each named by its two vertex ids.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edges: Option<Vec<[u32; 2]>>,
        /// Edges by rule, e.g. `{"sharper_than_deg":30}`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        select: Option<EdgeSelect>,
        /// The object's marked UV seams.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_seams: Option<bool>,
        /// Edges whose faces meet at more than this many degrees.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        angle_deg: Option<f32>,
        /// Clear instead of mark (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clear: Option<bool>,
    },
    /// Clears sharp edges: `all`, `edges`, `select`, `from_seams` or
    /// `angle_deg` (as in `mark_sharp`); none: the selection's edges.
    ClearSharp {
        /// Object name.
        object: String,
        /// Edges, each named by its two vertex ids.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edges: Option<Vec<[u32; 2]>>,
        /// Edges by rule.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        select: Option<EdgeSelect>,
        /// The object's marked UV seams.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_seams: Option<bool>,
        /// Edges whose faces meet at more than this many degrees.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        angle_deg: Option<f32>,
        /// Every sharp edge (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        all: Option<bool>,
    },
    /// Weighted normals (Blender's Weighted Normal modifier, applied): stores
    /// custom normals weighted by face area, corner angle or both.
    WeightedNormals {
        /// Object name.
        object: String,
        /// `face_area` (default), `corner_angle` or `face_area_angle`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<WeightModeArg>,
        /// 1..=100 (default 50: weight by value alone; higher favours large
        /// faces/angles more).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        weight: Option<u32>,
        /// Values closer than this share a weight rank (default 0.01).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        threshold: Option<f32>,
        /// Do not smooth across sharp edges and flat faces (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keep_sharp: Option<bool>,
        /// Faces whose corners get the normals (default: `target`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// `object` (default) or `selection`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<Target>,
    },
    /// Makes face winding consistent and points it outwards (Blender's
    /// Recalculate Outside / Inside).
    RecalculateNormals {
        /// Object name.
        object: String,
        /// Point inwards instead (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        inside: Option<bool>,
        /// Faces to fix (default: `target`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// `object` (default) or `selection`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<Target>,
    },
    /// Reverses face winding (Blender's Flip Normals).
    FlipNormals {
        /// Object name.
        object: String,
        /// Faces to flip (default: `target`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// `object` (default) or `selection`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<Target>,
    },
    /// Sets custom normals: one `direction`, or copied from the nearest
    /// face of `from_object` (interpolated); `clear` removes them.
    SetNormals {
        /// Object name.
        object: String,
        /// Unit direction for every corner of the faces.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction: Option<[f32; 3]>,
        /// Copy the normals of this object's nearest surface point.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_object: Option<String>,
        /// Remove the custom normals instead (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clear: Option<bool>,
        /// Faces whose corners get the normals (default: `target`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// `object` (default) or `selection`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<Target>,
    },
    /// Smooths vertices towards their neighbours (Blender's Smooth
    /// Vertices; `preserve_volume` keeps the volume like Laplacian Smooth;
    /// `taubin` smooths without shrinking).
    Smooth {
        /// Object name.
        object: String,
        /// Vertex ids; default: the selection's vertices, else all.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertices: Option<Vec<u32>>,
        /// Smooth the vertices of these faces.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// How far each pass moves towards the neighbour mean, 0..=1 (default 0.5).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        factor: Option<f32>,
        /// Passes, 1..=1000 (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repeat: Option<u32>,
        /// Axes that may change, e.g. `"xy"` (default `"xyz"`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        axes: Option<String>,
        /// Keep the mesh's volume (default false).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        preserve_volume: bool,
        /// Keep open-boundary vertices in place (default false).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        pin_boundary: bool,
        /// Taubin lambda/mu passes: smooth, then step back, so the surface
        /// does not shrink (default false).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        taubin: bool,
    },
    /// Splits faces off into new objects (Blender's Separate).
    Separate {
        /// Object name.
        object: String,
        /// What goes into new objects (default `selected`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<SeparateMode>,
        /// `selected`: these face ids; default: the face selection.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Base name of the new objects (default: the object's name; made
        /// unique: `rock.1`, `rock.2`, ...).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// Splits faces with more than three corners into triangles. Warns of
    /// polygons whose triangles lie folded over others.
    Triangulate {
        /// Object name.
        object: String,
        /// Face ids; default: the face selection, else all faces.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// How quads split (default `beauty`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quad_method: Option<QuadMethodArg>,
        /// How larger polygons split (default `beauty`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ngon_method: Option<NgonMethodArg>,
    },
    /// Joins pairs of neighbouring triangles into quads (Blender's Tris to
    /// Quads).
    TrisToQuads {
        /// Object name.
        object: String,
        /// Face ids; default: the face selection, else all faces.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Largest angle between the two triangles' normals, degrees 0..=180
        /// (default 40).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        face_threshold_deg: Option<f32>,
        /// Largest deviation of a quad corner from 90 degrees, 0..=180
        /// (default 40).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shape_threshold_deg: Option<f32>,
        /// Keep triangles whose `uv0` differs across the shared edge (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uvs: Option<bool>,
        /// Do not join across marked UV seams (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seams: Option<bool>,
        /// Do not join across hard edges of stored normals (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sharp: Option<bool>,
        /// Do not join faces of different materials (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        materials: Option<bool>,
        /// Keep triangles whose vertex colours differ across the edge (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        colors: Option<bool>,
    },
    /// Mirrors one half of an object onto the other along an axis and
    /// welds them at the plane (Blender's Symmetrize).
    Symmetrize {
        /// Object name.
        object: String,
        /// Mirror axis (default `x`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        axis: Option<Axis>,
        /// The half that is kept and copied (default `negative`: -X to +X,
        /// Blender's default).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keep: Option<SymmetrizeKeep>,
        /// Plane position along the axis (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset: Option<f32>,
        /// Vertices this close to the plane are welded (default 1e-4).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        merge_distance: Option<f32>,
    },
    /// Replaces the chosen vertices' geometry with their convex hull, or
    /// puts the hull in a new object.
    ConvexHull {
        /// Object name.
        object: String,
        /// Vertex ids; default: the selection's vertices, else all.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertices: Option<Vec<u32>>,
        /// The vertices of these faces.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// New object for the hull; the source stays as it is.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Join coplanar-ish triangle pairs into quads (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        join_triangles: Option<bool>,
        /// Joining: largest angle between triangle normals (default 40).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        face_threshold_deg: Option<f32>,
        /// Joining: largest quad corner deviation from 90 degrees (default 40).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shape_threshold_deg: Option<f32>,
    },
    /// Rebuilds the object as an even grid of quads over the same volume,
    /// closed and manifold (Blender's Voxel Remesh). Every id changes; UVs
    /// go, vertex colours, weights, shape keys and materials carry over.
    Remesh {
        /// Object name.
        object: String,
        /// Voxel edge length (> 0), about the new quads' edge length.
        voxel_size: f32,
        /// Simplify flat areas into triangles, 0..=1 voxels of error (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        adaptivity: Option<f32>,
        /// Move the new vertices onto the old surface (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<bool>,
    },
    /// Creates a mesh of square tubes around a skeleton of points and edges
    /// with clean joints (Blender's Skin modifier), optionally with a
    /// matching skeleton.
    SkinMesh {
        /// New object's name (default `skin`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Skeleton points.
        points: Vec<[f32; 3]>,
        /// Edges, each two point indices (default: a chain in order).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edges: Option<Vec<[u32; 2]>>,
        /// Half the tube's width (default 0.25).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        radius: Option<f32>,
        /// One radius per point, instead of `radius`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        radii: Option<Vec<f32>>,
        /// Cut the tubes into about square faces (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        even: Option<bool>,
        /// Also create this skeleton, a joint per point (`point_<i>`), and
        /// weight the mesh to it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skeleton: Option<String>,
    },
    /// Sweeps faces around an axis in steps (Blender's Spin).
    Spin {
        /// Object name.
        object: String,
        /// Face ids; default: the face selection, else all faces.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Axis direction (default `[0, 1, 0]`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        axis: Option<[f32; 3]>,
        /// A point on the axis (default the origin).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        center: Option<[f32; 3]>,
        /// Angle in degrees, -3600..=3600, not 0 (default 360).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        angle_deg: Option<f32>,
        /// Steps, 1..=4096 (default 12).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        steps: Option<u32>,
        /// A full turn joins its last step to the first (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        merge: Option<bool>,
    },
    /// Sweeps faces around an axis while moving along it (Blender's Screw).
    Screw {
        /// Object name.
        object: String,
        /// Face ids; default: the face selection, else all faces.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Distance along the axis per turn.
        offset: f32,
        /// Axis direction (default `[0, 1, 0]`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        axis: Option<[f32; 3]>,
        /// A point on the axis (default the origin).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        center: Option<[f32; 3]>,
        /// Turns, 0.01..=100 (default 1; negative turns the other way).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turns: Option<f32>,
        /// Steps per turn, 1..=4096 (default 12).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        steps: Option<u32>,
    },
    /// Makes objects children of another: they follow its moves, and
    /// `export_glb` writes them under its node. Cycles are refused.
    Parent {
        /// Child object(s).
        objects: NameList,
        /// The parent object (any kind but hair).
        to: String,
        /// Children stay where they are (default true); false: their transform is now read in the parent's space, so they move.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keep_world: Option<bool>,
    },
    /// Clears objects' parents.
    Unparent {
        /// Child object(s).
        objects: NameList,
        /// Stay in place (default true); false: the local transform becomes the world one, so they move.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keep_world: Option<bool>,
    },
    /// Adds an empty: a named transform without geometry, for grouping and
    /// pivots.
    AddEmpty {
        /// Name (must be new; default `empty`, made unique).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Position (default 0, 0, 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        translate: Option<[f32; 3]>,
        /// Rotation, Euler degrees X then Y then Z.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rotate_deg: Option<[f32; 3]>,
        /// Scale: one number or per axis.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scale: Option<ScaleArg>,
        /// Parent object; the transform is then in the parent's space.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<String>,
    },
    /// Sets an object's transform (moving its geometry and its children).
    /// Fields left out keep their value.
    SetTransform {
        /// Object.
        object: String,
        /// Position, in `space`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        translate: Option<[f32; 3]>,
        /// Rotation, Euler degrees X then Y then Z.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rotate_deg: Option<[f32; 3]>,
        /// Scale: one number or per axis.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scale: Option<ScaleArg>,
        /// Rotation as a unit quaternion `[x, y, z, w]` (instead of `rotate_deg`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quaternion: Option<[f32; 4]>,
        /// `local` (relative to the parent, default) or `world`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<TransformSpace>,
    },
    /// Moves an object's origin (its pivot and the zero of its transform)
    /// without moving its geometry or children.
    SetOrigin {
        /// Object.
        object: String,
        /// A world point, or `centroid`, `bbox_center`, `bottom` (bbox centre at its lowest y), `world` (0, 0, 0).
        to: OriginArg,
        /// Also reset the rotation and scale to none (like applying them; default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reset_axes: Option<bool>,
    },
    /// Puts objects in a named collection, or takes them out. An object can
    /// be in several; a collection exists while it has objects.
    Collection {
        /// Collection name.
        name: String,
        /// Object(s); `"*"` for all.
        objects: NameList,
        /// `add` (default) or `remove`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action: Option<CollectionAction>,
    },
    /// Gives linked duplicates or scatter instances a mesh of their own.
    MakeSingleUser {
        /// Object(s); `"*"` for all.
        objects: NameList,
    },
    /// Sets what an edit of a linked duplicate does, for every object that
    /// shares its mesh.
    SetLinkedEdit {
        /// Any object that shares the mesh.
        object: String,
        /// `all` or `single_user`.
        on_edit: LinkedEdit,
    },
    /// Scatters copies of objects over a surface: seeded, the same on every
    /// platform.
    Scatter {
        /// Object(s) to copy; several are picked at random.
        objects: NameList,
        /// Surface object.
        on: String,
        /// Chance of each object, in order (default equal).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        weights: Option<Vec<f32>>,
        /// Name of the result (default `scatter`, made unique; with several objects `name/object`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// How many copies (with `min_distance`, fewer may remain).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        count: Option<u32>,
        /// Copies per square unit of surface (instead of `count`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        density: Option<f32>,
        /// No two copies closer than this (Poisson-disk).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_distance: Option<f32>,
        /// Seed (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<u32>,
        /// Only on these faces (default: all).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<u32>>,
        /// Only on faces with this tag.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tag: Option<String>,
        /// Only on the faces selected on the surface (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selected: Option<bool>,
        /// Density weight per vertex (0 to 1): a vertex float layer, or a bone of the surface's skeleton.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertex_group: Option<String>,
        /// Turn each copy's +Y to the surface normal: 0 none to 1 full (default 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        align_normal: Option<f32>,
        /// Random turn about the copy's up axis, degrees `[min, max]` (default `[0, 360]`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        spin_deg: Option<[f32; 2]>,
        /// Random tilt away from the up axis, degrees `[min, max]` (default none).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tilt_deg: Option<[f32; 2]>,
        /// Random uniform scale `[min, max]` (default `[1, 1]`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scale: Option<[f32; 2]>,
        /// Moves each copy along its up axis (default 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset: Option<f32>,
        /// `instances` (default: the mesh stored once) or `mesh` (one real mesh).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<ScatterOutput>,
    },
    /// Adds or changes a camera. It looks along its -Z axis.
    SetCamera {
        /// Camera name: an existing camera is changed, a new name adds one (default `camera`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// `perspective` (default) or `orthographic`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        projection: Option<CameraProjection>,
        /// Vertical field of view, degrees (default 50).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fov_deg: Option<f32>,
        /// Orthographic: height of the view (default 5).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<f32>,
        /// Width over height (default: the viewer's; 1.777 for orthographic).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        aspect: Option<f32>,
        /// Near plane (default 0.1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        near: Option<f32>,
        /// Far plane (default 1000).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        far: Option<f32>,
        /// Position in the scene.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        translate: Option<[f32; 3]>,
        /// Rotation, Euler degrees X then Y then Z.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rotate_deg: Option<[f32; 3]>,
        /// Point to look at (instead of `rotate_deg`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        look_at: Option<[f32; 3]>,
    },
    /// Adds or changes a light (glTF `KHR_lights_punctual`). A sun or spot
    /// shines along its -Z axis.
    SetLight {
        /// Light name: an existing light is changed, a new name adds one (default `light`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// `sun`, `point` (default) or `spot`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<LightKindArg>,
        /// Linear RGB, 0 to 1 (default white).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<[f32; 3]>,
        /// Sun: lux (default 3). Point, spot: candela (default 100).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        intensity: Option<f32>,
        /// Distance where a point or spot light ends (default none).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range: Option<f32>,
        /// Spot: full cone angle, degrees (default 45).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        angle_deg: Option<f32>,
        /// Spot: soft part of the cone, 0 (hard) to 1 (default 0.15).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blend: Option<f32>,
        /// Position in the scene.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        translate: Option<[f32; 3]>,
        /// Rotation, Euler degrees X then Y then Z.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rotate_deg: Option<[f32; 3]>,
        /// Point to shine at (instead of `rotate_deg`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        look_at: Option<[f32; 3]>,
    },
    /// Exports objects as Wavefront OBJ (polygons kept, UVs, normals, face
    /// groups) with a material library.
    ExportObj {
        /// Object names; default all.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        objects: Option<Vec<String>>,
        /// Write the modifier stacks evaluated (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        apply_modifiers: Option<bool>,
        /// Normals to write, as for `export_glb` (default `object`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        normals: Option<NormalsArg>,
        /// Hard-edge angle for `auto`, degrees (default 30).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        angle_deg: Option<f32>,
        /// Write Z-up (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        z_up: Option<bool>,
        /// Where the caller should write the file. Echoed in the result; the core never touches the filesystem (the CLI writes it).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        /// Also export hidden objects (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include_hidden: Option<bool>,
    },
    /// Exports objects as one PLY (polygons kept, normals, UVs, colours).
    ExportPly {
        /// Object names; default all.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        objects: Option<Vec<String>>,
        /// Write the modifier stacks evaluated (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        apply_modifiers: Option<bool>,
        /// Normals to write, as for `export_glb` (default `object`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        normals: Option<NormalsArg>,
        /// Hard-edge angle for `auto`, degrees (default 30).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        angle_deg: Option<f32>,
        /// `binary` (default) or `ascii`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        format: Option<PlyFormatArg>,
        /// Write Z-up (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        z_up: Option<bool>,
        /// Where the caller should write the file. Echoed in the result; the core never touches the filesystem (the CLI writes it).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        /// Also export hidden objects (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include_hidden: Option<bool>,
    },
    /// Imports a PLY file (ASCII or binary) as one object, with normals,
    /// UVs and colours.
    ImportPly {
        /// Base64 bytes.
        data: String,
        /// Object name (default `ply`, made unique).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// The file is Z-up (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        z_up: Option<bool>,
    },
    /// Exports objects as a 3MF package for 3D printing: Z-up millimetres,
    /// one 3MF object per object, base colours.
    #[serde(rename = "export_3mf")]
    Export3mf {
        /// Object names; default all.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        objects: Option<Vec<String>>,
        /// Write the modifier stacks evaluated (default true).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        apply_modifiers: Option<bool>,
        /// Millimetres per scene unit (default 1000: 1 unit is 1 metre).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mm_per_unit: Option<f32>,
        /// Where the caller should write the file. Echoed in the result; the core never touches the filesystem (the CLI writes it).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        /// Also export hidden objects (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include_hidden: Option<bool>,
    },
}
}

/// What `separate` splits off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeparateMode {
    /// The given (or selected) faces become one new object.
    #[default]
    Selected,
    /// Every loose part but the first becomes a new object.
    Loose,
    /// Every material but the first becomes a new object.
    Material,
}

/// How `triangulate` splits quads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuadMethodArg {
    /// The split with the larger smallest angle.
    #[default]
    Beauty,
    /// Corner 0 to corner 2.
    Fixed,
    /// Corner 1 to corner 3.
    FixedAlternate,
    /// The shorter diagonal.
    ShortestDiagonal,
    /// The longer diagonal.
    LongestDiagonal,
}

/// How `triangulate` splits polygons with more than four corners.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NgonMethodArg {
    /// Ear clipping, then edge flips towards larger angles.
    #[default]
    Beauty,
    /// Ear clipping.
    Clip,
}

/// The half `symmetrize` keeps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SymmetrizeKeep {
    /// Keep the negative side and copy it onto the positive one.
    #[default]
    Negative,
    /// Keep the positive side and copy it onto the negative one.
    Positive,
}

/// How `create_primitive` fills a circle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CircleFill {
    /// One polygon.
    #[default]
    Ngon,
    /// A centre vertex and a fan of triangles.
    TriangleFan,
}

/// `cloth_simulate` rest bending angles (`rest_bend`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ClothRestBend {
    /// Flat everywhere (cut cloth).
    Flat,
    /// The shape the cloth starts in.
    Start,
    /// The `rest_object`'s angles.
    RestObject,
}

/// `cloth_simulate` self-collision exclusion (`self_exclusion`; see
/// [`crate::ops::cloth::SelfExclusion`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ClothSelfExclusion {
    /// Triangles within four links of a vertex (the default).
    Rings,
    /// Triangles nearer than the contact distance at rest along the cloth.
    Rest,
}

/// `cloth_simulate` bending model choice (`bend_model_from`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ClothBendModelFrom {
    /// The rest (target) angle.
    Target,
    /// The start's angle and the rest's.
    Start,
}

/// `cloth_simulate` fabric preset: density (kg/m²), stretch, shear (N/m),
/// bending stiffness (N·m) and damping (1/s). Cotton, silk, denim,
/// leather and rubber are Blender's cloth presets of those names and wool a
/// fabric between Blender's Cotton and Denim, each measured on Blender
/// (black box) and matched in our units
/// ([`crate::ops::cloth::presets`]); jersey is not calibrated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ClothMaterial {
    /// Blender's Cotton.
    Cotton,
    /// Blender's Silk (light, limp).
    Silk,
    /// Blender's Denim (heavy).
    Denim,
    /// Blender's Leather (stiff).
    Leather,
    /// Blender's Rubber (heavy, stretchy).
    Rubber,
    /// Between Blender's Cotton and Denim.
    Wool,
    /// Jersey knit: 0.2, 300, 100, 5e-6, damping 1 (stretchy; hand-picked,
    /// not calibrated: Blender has no such preset).
    Jersey,
    /// Cotton twill of a cap crown (from published fabric data, not
    /// Blender; with shape matching).
    Twill,
    /// Twill fused to an interfacing (a structured cap's front panels).
    TwillStructured,
    /// Stiffened wool hat felt.
    Felt,
}

/// The jersey preset (not calibrated).
const JERSEY: crate::ops::cloth::FabricPreset = crate::ops::cloth::FabricPreset {
    name: "jersey",
    density: 0.2,
    stretch: 300.0,
    shear: 100.0,
    bend: 5e-6,
    damping: 1.0,
};

impl ClothMaterial {
    /// The preset's density, stiffness and damping.
    pub fn preset(self) -> crate::ops::cloth::FabricPreset {
        use crate::ops::cloth::presets::*;
        match self {
            ClothMaterial::Cotton => COTTON,
            ClothMaterial::Silk => SILK,
            ClothMaterial::Denim => DENIM,
            ClothMaterial::Leather => LEATHER,
            ClothMaterial::Rubber => RUBBER,
            ClothMaterial::Wool => WOOL,
            ClothMaterial::Jersey => JERSEY,
            ClothMaterial::Twill => TWILL,
            ClothMaterial::TwillStructured => TWILL_STRUCTURED,
            ClothMaterial::Felt => FELT,
        }
    }

    /// The preset's name.
    pub fn as_str(self) -> &'static str {
        self.preset().name
    }

    /// The shape-matching stiffness the preset sets (1/s²; the stiff
    /// fabrics), if any.
    pub fn shape_stiffness(self) -> Option<f32> {
        crate::ops::cloth::presets::shape_stiffness_of(self.preset().name)
    }
}

/// `cloth_simulate` `look`: how the simulated cloth is rendered and
/// exported (`meshforge::ops::cloth::ClothLook`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClothLookArg {
    /// Wall thickness in metres (default 0.003; 0 = no thickness).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thickness: Option<f32>,
    /// Shell placement in [-1, 1] (default 0: centred on the cloth).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<f32>,
    /// Catmull-Clark levels before the thickness, 0..=3 (default 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subdivide: Option<u32>,
}

/// `cloth_simulate` `backend` (feature `gpu`).
#[cfg(feature = "gpu")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComputeBackend {
    /// The GPU on real hardware for a big enough job, else the CPU.
    Auto,
    /// The CPU (deterministic; the default).
    Cpu,
    /// The GPU on any adapter (software ones too), else the CPU.
    Gpu,
}

#[cfg(feature = "gpu")]
impl From<ComputeBackend> for crate::gpu::Backend {
    fn from(b: ComputeBackend) -> Self {
        match b {
            ComputeBackend::Auto => crate::gpu::Backend::Auto,
            ComputeBackend::Cpu => crate::gpu::Backend::Cpu,
            ComputeBackend::Gpu => crate::gpu::Backend::Gpu,
        }
    }
}

/// `cloth_simulate` result.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ClothInfo {
    /// The fabric preset used (`default`: none, the solver's defaults).
    pub material: String,
    /// Frames simulated.
    pub frames: u32,
    /// Simulated time (s).
    pub seconds: f32,
    /// True if the cloth came to rest (and, with `until_rest`, stopped).
    pub at_rest: bool,
    /// The frame it came to rest at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest_frame: Option<u32>,
    /// Root-mean-square speed of the free vertices at the end (m/s).
    pub rms_speed: f32,
    /// Largest stretch of an edge against its rest length (0.01 = 1 %).
    pub max_strain: f32,
    /// 95th percentile of the edges' stretch.
    pub p95_strain: f32,
    /// Largest positive edge strain (`length / rest - 1`; 0 if no edge is
    /// longer than at rest).
    #[serde(default)]
    pub max_stretch: f32,
    /// Most negative edge strain (0 if no edge is shorter than at rest).
    #[serde(default)]
    pub max_compression: f32,
    /// The edges furthest from their rest length (`worst_edges` of them),
    /// largest `|strain|` first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worst_edges: Vec<ClothEdgeStrain>,
    /// With `check_crossings`: the cloth's crossing face pairs before and
    /// after the run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crossings: Option<ClothCrossings>,
    /// With `untangle`: crossing triangle pairs before and after the
    /// untangle step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub untangle: Option<ClothUntangle>,
    /// Pinned vertices.
    pub pinned: usize,
    /// Cloth vertices left inside a collider (0 when clean).
    pub penetrations: usize,
    /// Deepest of them (m).
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub max_penetration: f32,
    /// With `target_object`: the free vertices' distance to its surface
    /// at the end (m).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_distance: Option<ClothTargetDistance>,
    /// The colliders.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub colliders: Vec<String>,
    /// The colliders that moved (`collider_motion`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moving: Vec<String>,
    /// Pins bound to `pin_to`'s surface.
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub pins_bound: usize,
    /// Largest distance of a bound pin from its place on the surface at
    /// the end (m; 0 unless a bound triangle collapsed).
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub pin_drift: f32,
    /// Where it ran and why (builds with the `gpu` feature): `gpu`,
    /// `cpu`, `cpu (no adapter)`, `cpu (software adapter)`, `cpu (below
    /// size)`, `cpu (no gpu path)`, `cpu (gpu failed)` or `cpu (gpu
    /// failed: device)`.
    #[cfg(feature = "gpu")]
    #[serde(default)]
    pub backend: String,
}

/// `cloth_simulate` `worst_edges` entry: a cloth edge against its rest
/// length.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ClothEdgeStrain {
    /// The edge's vertices.
    pub a: u32,
    /// The other vertex.
    pub b: u32,
    /// Rest length (the length before the run).
    pub rest: f32,
    /// Length now.
    pub length: f32,
    /// `length / rest - 1`: positive stretched, negative compressed.
    pub strain: f32,
}

/// `cloth_simulate` `untangle` result (`ops::cloth::UntangleReport`):
/// crossing triangle pairs of the cloth (its faces fanned) before and
/// after the untangle step.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ClothUntangle {
    /// Crossing triangle pairs before.
    pub before: usize,
    /// False if the first scan stopped at its cap (`before` is then a lower
    /// bound, and nothing was moved).
    pub before_complete: bool,
    /// Crossing triangle pairs after.
    pub after: usize,
    /// False if the last scan stopped at its cap.
    pub complete: bool,
    /// Rounds run.
    pub rounds: u32,
    /// Vertices moved.
    pub moved: usize,
    /// Largest move (m).
    pub max_move: f32,
}

/// `cloth_simulate` `check_crossings` result: face pairs of the cloth that
/// pass through each other (triangles sharing an edge are not tested;
/// coplanar overlap does not count).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ClothCrossings {
    /// Crossing face pairs before the run.
    pub before: usize,
    /// After it.
    pub after: usize,
    /// Pairs crossing after the run that did not before (compared over
    /// the first 65,536 pairs of each).
    #[serde(default)]
    pub new: usize,
    /// True if `new` is exact: both scans were complete and kept every
    /// pair (at most 65,536); false: `new` is a lower bound (and on
    /// replies from before this field, which cannot say).
    #[serde(default)]
    pub new_exact: bool,
    /// The first of them before (at most 16, sorted, lower face first).
    pub before_pairs: Vec<[u32; 2]>,
    /// The first after.
    pub after_pairs: Vec<[u32; 2]>,
    /// True if both scans tested every pair; false if the work cap
    /// (16,777,216 tested pairs a scan, or 4 times that many visited)
    /// stopped one, and the counts are lower bounds.
    #[serde(default = "yes")]
    pub complete: bool,
}

/// `cloth_simulate` `target_regions`: a part of the cloth pulled harder or
/// softer towards `target_object`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClothTargetRegion {
    /// The region's vertices (faces pick their vertices).
    pub select: Selector,
    /// Multiplier of `target_strength` there (0 = not pulled; at most 1000).
    pub weight: f32,
}

/// `cloth_simulate` `target_object`: how far the cloth ended from the
/// target's surface, over its free vertices (m).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ClothTargetDistance {
    /// Mean distance.
    pub mean: f32,
    /// 95th percentile.
    pub p95: f32,
    /// Largest.
    pub max: f32,
}

/// `cloth_simulate` `regions`: a part of the cloth with its own stiffness.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClothRegion {
    /// The region's vertices (faces pick their vertices), e.g.
    /// `{"tag":"front_panels"}`.
    pub select: Selector,
    /// Multiplier of `bend` on the region (default 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bend_scale: Option<f32>,
    /// Multiplier of `stretch` and `shear` on the region (default 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stretch_scale: Option<f32>,
    /// Shape-matching stiffness of the region (1/s²; 0 = none), replacing
    /// the cloth's `shape_stiffness` there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape_stiffness: Option<f32>,
}

/// `cloth_simulate` `collider_motion`: how one collider moves.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColliderMotion {
    /// The collider (listed in `colliders`).
    pub object: String,
    /// Keyframes, at least one; frames in increasing order. Before the
    /// first key the collider holds it, after the last it holds the last.
    pub keys: Vec<MotionKey>,
    /// Centre of the keys' `rotate` (default the origin).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pivot: Option<[f32; 3]>,
}

/// One keyframe of a [`ColliderMotion`]. Between keys every number is
/// interpolated linearly.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MotionKey {
    /// Frame of the simulation (0 = its start).
    pub frame: u32,
    /// Skeleton pose (skinned colliders): joint name -> `[rx, ry, rz]`
    /// degrees, as in `pose`; joints not named are in bind pose at this
    /// key. Without `rotations` in any key the collider keeps the shape it
    /// shows now (its stored pose, if any).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotations: Option<std::collections::BTreeMap<String, [f32; 3]>>,
    /// Rigid turn after the pose: Euler degrees about X, then Y, then Z,
    /// around `pivot`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotate: Option<[f32; 3]>,
    /// Rigid move after the turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translate: Option<[f32; 3]>,
}

/// `hair_fur` texture options.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HairFurTexture {
    /// Shell texture side in pixels 16..=2048 (default 256); the fin
    /// texture is `size x size/2`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u32>,
    /// Fraction of shell texels holding a hair 0..=1 (default 0.5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub density: Option<f32>,
    /// Random shortening of hairs 0..=1 (default 0.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length_random: Option<f32>,
    /// Linear RGB colour 0..=1 (default `[0.35, 0.25, 0.15]`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<[f32; 3]>,
    /// Seed (default 0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u32>,
}

/// `hair_cards` `bake` options.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HairCardsBake {
    /// Atlas size in pixels `[width, height]` (default `[1024, 512]`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<[u32; 2]>,
    /// Per-strand brightness variation 0..=1 (default 0.15).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_variation: Option<f32>,
    /// Seed of the per-strand variation and ids (default 0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u32>,
    /// The material's alpha cutoff (default 0.3; `union` alpha only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alpha_cutoff: Option<f32>,
    /// How the alpha map combines the cards of a cell (default `union`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alpha: Option<HairCardsAlpha>,
}

/// `hair_cards` `bake.alpha`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HairCardsAlpha {
    /// Union of the cell's cards' strands; material alpha-tested (mask).
    Union,
    /// Mean coverage of one card; material alpha-blended (blend).
    Coverage,
}

/// The path of `bridge`'s cut rings ([`crate::ops::BridgeCurve`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BridgeInterpolation {
    /// Straight lines.
    #[default]
    Linear,
    /// Curves leaving each loop along its axis (elbows).
    Path,
    /// Curves going on in the direction of the faces beside the loops.
    Surface,
}

impl From<BridgeInterpolation> for crate::ops::BridgeCurve {
    fn from(b: BridgeInterpolation) -> Self {
        match b {
            BridgeInterpolation::Linear => crate::ops::BridgeCurve::Linear,
            BridgeInterpolation::Path => crate::ops::BridgeCurve::Path,
            BridgeInterpolation::Surface => crate::ops::BridgeCurve::Surface,
        }
    }
}

/// A border `limited_dissolve` keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DissolveDelimit {
    /// Between faces wound against each other: these never share an edge
    /// here, so this always holds.
    Normal,
    /// Between materials.
    Material,
    /// Marked UV seams.
    Seam,
    /// Sharp edges and the borders of flat-shaded faces.
    Sharp,
    /// UV island borders (and colour borders).
    Uv,
}

/// What `knife` does with an end inside a face.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KnifeEndsArg {
    /// Cut back to the line's last crossing.
    #[default]
    Trim,
    /// Carried straight on to the face's outline.
    Extend,
    /// Kept, joined to the outline by a helper edge.
    Join,
}

impl From<KnifeEndsArg> for crate::ops::KnifeEnds {
    fn from(e: KnifeEndsArg) -> Self {
        match e {
            KnifeEndsArg::Trim => crate::ops::KnifeEnds::Trim,
            KnifeEndsArg::Extend => crate::ops::KnifeEnds::Extend,
            KnifeEndsArg::Join => crate::ops::KnifeEnds::Join,
        }
    }
}

/// How `fill` closes a loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FillMode {
    /// One n-gon per loop (loops inside others become triangulated holes).
    Ngon,
    /// Triangles.
    Triangles,
    /// A triangle fan around a new centre vertex per loop.
    Fan,
}

/// `place` contact rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaceContact {
    /// The base reaches the lowest surface under the footprint: nothing
    /// floats; higher ground goes into the object.
    Full,
    /// Stops at the first touch (spans, lids, parts on parts).
    First,
}

/// A box anchor along one axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoxAnchor {
    /// The low side.
    Min,
    /// The middle.
    Center,
    /// The high side.
    Max,
}

/// `check_contacts` `require`: the most of each allowed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContactRequire {
    /// Floating objects allowed (0: everything stands on something).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floating: Option<usize>,
    /// Intersecting pairs allowed (pairs with the ground do not count).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intersecting: Option<usize>,
    /// Least `spread` a contact needs to hold a part up (world units; e.g.
    /// 0.05): a part touching only at a point or along a sliver then floats.
    /// Intersecting pairs always hold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_support: Option<f32>,
}

/// `place` / `align` result.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlacementInfo {
    /// What it was placed on or aligned to.
    pub on: Vec<String>,
    /// The translation applied (to `object` and `with`).
    pub moved: [f32; 3],
    /// `place`: how far it moved along the direction to reach contact,
    /// before `sink` (positive: it floated that high; negative: it was
    /// sunk that deep and came up).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap_closed: Option<f32>,
    /// `place`: the sink applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sink: Option<f32>,
    /// `place`: where it touches (up to 4 points): `full`, the lowest ground
    /// under the footprint; `first`, the first contact.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contact_points: Vec<[f32; 3]>,
    /// `place` `full`: how deep the highest ground under the footprint goes
    /// into the object (the sink plus the ground's rise).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embed_max: Option<f32>,
    /// `place` `full`: footprint points with no surface under them
    /// (overhangs).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub missed: usize,
    /// `place` with `align_normal`: how far it tilted, degrees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation_deg: Option<f32>,
}

/// `check_contacts` result.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ContactsInfo {
    /// Objects checked (the ground included).
    pub objects: usize,
    /// The ground object, or `"y=0"`.
    pub ground: String,
    /// The tolerance used.
    pub tolerance: f32,
    /// Pairs touching within the tolerance.
    pub contact: usize,
    /// Pairs whose surfaces cross or one inside the other.
    pub intersecting: usize,
    /// Pairs with close boxes but a gap between the surfaces.
    pub gap: usize,
    /// The floating objects: not connected (through contacts) to the
    /// ground.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub floating: Vec<FloatingInfo>,
    /// Neighbouring pairs (boxes within the tolerance), up to `limit`:
    /// `{a, b, kind: contact | intersecting | gap, distance}`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pairs: Vec<ContactPair>,
}

/// One pair of `check_contacts`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ContactPair {
    /// First object.
    pub a: String,
    /// Second object.
    pub b: String,
    /// `contact`, `intersecting` or `gap`.
    pub kind: String,
    /// Nearest distance between the surfaces (0 when intersecting).
    pub distance: f32,
    /// `contact`: vertices of either object within the tolerance of the
    /// other (at least 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub support: Option<usize>,
    /// `contact`: how far apart those points spread (0: a single point).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spread: Option<f32>,
}

/// One floating object of `check_contacts`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FloatingInfo {
    /// The object.
    pub object: String,
    /// How far its group must drop to touch what is under it (absent
    /// when nothing is under it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap: Option<f32>,
    /// What is under it (an object, or `"y=0"`), else the nearest grounded
    /// object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub below: Option<String>,
    /// Objects it touches too thinly for `require.min_support`: the first 100,
    /// then `and N more` if there are more.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub weak: Vec<String>,
    /// The base of the floating group it belongs to, when not itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// A command (or batch) that grounds the group, on the group's base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<serde_json::Value>,
}

/// One failure of a check command.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CheckFailure {
    /// The object.
    pub object: String,
    /// `floating` or `intersecting`.
    pub problem: String,
    /// What is wrong and what to do, in words.
    pub detail: String,
    /// A command (or batch) that fixes it, when one can be given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<serde_json::Value>,
}

/// `vertex_group_assign` mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssignModeArg {
    /// The weight replaces the old one.
    Replace,
    /// Added to the old weight (at most 1).
    Add,
    /// Subtracted from the old weight (at 0 the vertex leaves the group).
    Subtract,
}

/// `shrinkwrap` mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WrapModeArg {
    /// The closest point of the target.
    Nearest,
    /// Along each vertex's normal, either way (vertices whose line misses
    /// the target stay).
    Project,
}

/// `snap_to_surface` anchor: a named point of the object, or a point.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    untagged,
    expecting = "\"min_y\", \"center\", \"origin\" or an [x, y, z] point"
)]
pub enum Anchor {
    /// A named anchor.
    Named(AnchorKind),
    /// An explicit point (in the object's coordinates, which are world
    /// coordinates).
    Point([f32; 3]),
}

/// Named `snap_to_surface` anchors.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnchorKind {
    /// Centre of the bottom of the bounding box (where a part stands).
    MinY,
    /// Centre of the bounding box.
    Center,
    /// The world origin (for parts modelled around it).
    Origin,
}

/// `shrinkwrap` result.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FitInfo {
    /// The target object.
    pub target: String,
    /// Vertices that moved.
    pub moved: usize,
    /// Largest distance a vertex moved.
    pub max_displacement: f32,
    /// Faces that turned over (normal turned by more than 90 degrees).
    pub flipped: usize,
    /// Up to 8 of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flipped_faces: Vec<u32>,
    /// `project`: vertices whose normal line missed the target (not moved).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub missed: usize,
    /// Faces around the moved vertices left with (near) zero area.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub degenerate: usize,
    /// Face pairs of the object that the wrap made pass through each other.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub self_intersections: usize,
}

/// `snap_to_surface` result.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SnapInfo {
    /// The target object.
    pub target: String,
    /// Where the anchor landed (on the surface, plus the offset).
    pub point: [f32; 3],
    /// The surface normal there.
    pub normal: [f32; 3],
    /// How far the anchor moved.
    pub translate: [f32; 3],
    /// How far the object turned (`align_normal`), degrees.
    pub rotation_deg: f32,
}

/// `convex_hull` result.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HullInfo {
    /// The object the hull went into (`name`, or the source object).
    pub object: String,
    /// Chosen vertices on the hull (its corners).
    pub hull_vertices: usize,
    /// Hull triangles before `join_triangles`.
    pub triangles: usize,
    /// Hull faces after joining (quads and triangles).
    pub faces: usize,
    /// Chosen points inside or on the hull but not corners of it.
    pub interior_points: usize,
}

/// `check_poke_through` result.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PokeInfo {
    /// The body.
    pub against: String,
    /// No vertex inside and no crossing.
    pub clean: bool,
    /// Garment vertices tested.
    pub vertices: usize,
    /// Garment vertices inside the body (or closer than `clearance`).
    pub inside: usize,
    /// How far the deepest one is past the allowed surface.
    pub max_depth: f32,
    /// The deepest ones: `{vertex, position, depth}`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub samples: Vec<PokeSampleInfo>,
    /// Garment/body triangle pairs that pass through each other.
    pub crossings: usize,
    /// Points where they cross, spread over all crossings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub crossing_points: Vec<[f32; 3]>,
    /// False when the crossing count stopped at its work cap (`crossings`
    /// is then a lower bound); left out when true.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub complete: bool,
}

fn yes() -> bool {
    true
}

fn is_true(b: &bool) -> bool {
    *b
}

/// One garment vertex inside the body.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PokeSampleInfo {
    /// Garment vertex id.
    pub vertex: u32,
    /// Its position.
    pub position: [f32; 3],
    /// How far past the allowed surface (inside the body, plus the clearance).
    pub depth: f32,
}

/// One joint of `create_skeleton` / `auto_weights`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointArg {
    /// Unique joint name.
    pub name: String,
    /// Parent joint name (listed earlier); omit for a root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Joint position `[x, y, z]`.
    pub head: [f32; 3],
    /// Where the bone ends. Used for joints without children (a
    /// `<name>_end` tip joint is added there); a joint with children ends
    /// at the child it points to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tail: Option<[f32; 3]>,
}

/// `auto_weights` option profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WeightsProfile {
    /// For plain skinning (Unity, Unreal, plain glTF, three.js).
    Default,
    /// For runtimes that apply corrective shapes: the `hlab` passes and
    /// smoother finger roots.
    CorrectivesRuntime,
    /// The profile tuned to MakeHuman's weights (the default before 0.4):
    /// the hip crease, clavicle and face passes, no reach cap.
    Hlab,
}

/// `auto_weights` shoulder weighting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShoulderStyleArg {
    /// Bone heat (default).
    Heat,
    /// Wider shoulder falloff, for bodies with shoulder corrective shapes.
    Correctives,
}

/// A skeleton made or used by a command.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SkeletonInfo {
    /// Name.
    pub name: String,
    /// Joints (tip joints included).
    pub joints: usize,
    /// `<name>_end` tip joints added at leaf tails.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tips: Vec<String>,
}

/// What `auto_weights` / `transfer_weights` wrote.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SkinInfo {
    /// Skeleton the objects are bound to.
    pub skeleton: String,
    /// Objects weighted.
    pub objects: usize,
    /// Live vertices of those objects.
    pub vertices: usize,
    /// Vertices with at least one influence.
    pub weighted: usize,
    /// Vertices with none (0 unless a warning says why).
    pub unweighted: usize,
    /// Most influences on one vertex.
    pub max_influences: usize,
    /// Joints in the skeleton.
    pub joints: usize,
    /// Joints with weight on some vertex.
    pub joints_used: usize,
    /// Full replies only: per-joint and per-object detail.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<SkinDetail>,
}

/// Result of the weight-editing commands (`weights_*`, `vertex_group_*`).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct WeightsInfo {
    /// The group acted on, if one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// `joint` (skin weights) or `layer` (a weight layer).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Vertices chosen.
    pub vertices: usize,
    /// Vertices whose weights changed.
    pub changed: usize,
    /// Influences removed.
    pub removed: usize,
    /// Influences added.
    pub added: usize,
    /// Vertices left as they were (normalize: nothing unlocked to scale,
    /// or locked weights over 1; assign: 8 larger influences already).
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub skipped: usize,
    /// Influences dropped to stay within 8 per vertex.
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub capped: usize,
    /// `weights_mirror`: vertices without a mirrored partner (unchanged).
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub unmatched: usize,
    /// Skin weights afterwards, whole object: most influences on a vertex.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_influences: Option<usize>,
    /// Skin weights afterwards: weighted vertices whose weights do not sum
    /// to 1 (within 1e-4).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unnormalized: Option<usize>,
    /// Skin weights afterwards: vertices without any influence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unweighted: Option<usize>,
}

/// The side `weights_mirror` copies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MirrorSideArg {
    /// Where the axis is positive.
    Positive,
    /// Where the axis is negative.
    Negative,
}

/// `skin.detail` (full replies).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SkinDetail {
    /// Per joint with weight: vertices whose largest weight is on it.
    pub dominant: Vec<JointCount>,
    /// Per object: live vertices, and (transfer) how they were found.
    pub objects: Vec<SkinObjectDetail>,
    /// True if the solver fell back (inpainting or closest point) for
    /// the whole input.
    pub fallback_used: bool,
}

/// A joint and a vertex count.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct JointCount {
    /// Joint name.
    pub joint: String,
    /// Vertices.
    pub vertices: usize,
}

/// One object of `skin.detail`.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SkinObjectDetail {
    /// Object name.
    pub name: String,
    /// Live vertices.
    pub vertices: usize,
    /// `transfer_weights`: vertices matched to the source surface.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched: Option<usize>,
    /// `transfer_weights`: vertices filled in by inpainting.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inpainted: Option<usize>,
}

/// `pose` output, and `query`'s `pose` for a posed object.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct PoseInfo {
    /// Skeleton the object is bound to.
    pub skeleton: String,
    /// Posed joints: `[rx, ry, rz]` Euler degrees (X, then Y, then Z, in
    /// the joint's bind frame). Empty in bind pose.
    pub rotations: std::collections::BTreeMap<String, [f32; 3]>,
    /// Bounding box of the posed mesh (what preview shows).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bbox: Option<BBox>,
    /// Bounding box in bind pose (what edits act on and export writes).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bind_bbox: Option<BBox>,
    /// Largest distance a vertex moved from its bind position.
    pub max_offset: f32,
    /// Enclosed volume of the posed mesh (only when it is closed).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume: Option<f64>,
    /// The posed mesh has no boundary loops.
    pub closed: bool,
    /// `pose` with `skeleton`: every object posed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<String>,
    /// Joints posed by `sample_action` (translation, rotation, scale keys).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub keyed_joints: Vec<String>,
}

/// `load_font` output.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct FontInfo {
    /// The name `create_text` uses.
    pub name: String,
    /// Family name from the font's `name` table (may be empty).
    pub family: String,
    /// Glyphs in the font.
    pub glyphs: u32,
    /// Units per em.
    pub units_per_em: f32,
    /// Cap height as a fraction of the em.
    pub cap_height_em: f32,
    /// File size.
    pub bytes: usize,
    /// Fonts loaded in the session now.
    pub loaded: Vec<String>,
}

/// `create_text` horizontal alignment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextAlign {
    /// Lines start at x = 0.
    Left,
    /// Lines are centred on x = 0.
    Center,
    /// Lines end at x = 0.
    Right,
}

/// `create_text` vertical placement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextVAlign {
    /// First baseline at y = 0.
    Baseline,
    /// First cap top at y = 0.
    Top,
    /// The block (first cap top to last baseline) centred on y = 0.
    Center,
    /// Last baseline at y = 0.
    Bottom,
}

/// `create_text` output.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct TextInfo {
    /// Glyphs drawn (whitespace and missing characters excluded).
    pub glyphs: usize,
    /// Lines.
    pub lines: usize,
    /// Width of the widest line (advance-based).
    pub width: f32,
    /// First cap top to last baseline.
    pub height: f32,
    /// The drawn characters in order (with `per_glyph`, object `name/i`
    /// holds the i-th of them); sent only when it differs from the text
    /// without whitespace (some characters missing or blank).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub drawn: String,
    /// Characters the font lacks (left out, advancing like a space).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub missing: String,
    /// The font used (`builtin`, or the loaded font's name).
    pub font: String,
    /// The bevel width used (0 without a bevel; less than asked where
    /// `bevel_reduced` lists glyphs).
    #[serde(skip_serializing_if = "is_zero_f32")]
    pub bevel: f32,
    /// Glyphs whose bevel was narrowed or dropped (strokes too thin).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub bevel_reduced: String,
}

fn is_zero_f32(x: &f32) -> bool {
    *x == 0.0
}

fn is_zero_usize(x: &usize) -> bool {
    *x == 0
}

/// One `loft` cross-section.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoftSectionArg {
    /// Closed outline as `[x, z]` points in the section's plane. Default:
    /// the previous section's points (the first section must give them).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub points: Option<Vec<[f32; 2]>>,
    /// Height (default: the section's index, 0, 1, 2, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<f32>,
    /// Translation added after `y` (default none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<[f32; 3]>,
    /// Scale in the section's plane: a number or `[sx, sz]` (default 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<SectionScale>,
    /// Rotation: a number twists around Y (degrees); `[rx, ry, rz]` Euler
    /// degrees X then Y then Z tilts the section (default none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotate_deg: Option<SectionRotate>,
}

/// `loft` section scale: uniform or per axis in the section plane.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SectionScale {
    /// Same in x and z.
    Uniform(f32),
    /// `[sx, sz]`.
    Xz([f32; 2]),
}

/// `loft` section rotation: a twist around Y, or Euler angles.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SectionRotate {
    /// Degrees around Y.
    Twist(f32),
    /// Euler degrees, X then Y then Z.
    Euler([f32; 3]),
}

/// Every `op` name, in declaration order. Keep in sync with [`Command::op_name`]
/// (a test checks each has an example in `docs/command-api.md`).
pub const ALL_OPS: &[&str] = &[
    "create_primitive",
    "delete_object",
    "rename_object",
    "set_visibility",
    "extrude",
    "subdivide",
    "mirror",
    "merge_by_distance",
    "loop_cut",
    "delete_faces",
    "decimate",
    "transform",
    "bevel",
    "array",
    "solidify",
    "add_modifier",
    "set_modifier",
    "remove_modifier",
    "move_modifier",
    "apply_modifier",
    "set_modifiers",
    "uv_unwrap",
    "mark_seam",
    "uv_pin",
    "uv_texel",
    "uv_udim",
    "uv_lightmap",
    "uv_stitch",
    "uv_align",
    "uv_relax",
    "select",
    "query",
    "import_gltf",
    "import_obj",
    "export_glb",
    "undo",
    "redo",
    "set_limits",
    "inset",
    "displace",
    "set_material",
    "duplicate",
    "join",
    "boolean",
    "checkpoint",
    "restore",
    "list_checkpoints",
    "drop_checkpoint",
    "tag",
    "untag",
    "import_stl",
    "export_stl",
    "helix",
    "thread",
    "sweep",
    "pipe",
    "revolve",
    "loft",
    "animal",
    "asset",
    "vehicle",
    "garment",
    "create_text",
    "curve_create",
    "curve_edit",
    "curve_to_mesh",
    "load_font",
    "load_image",
    "generate_texture",
    "bake_ao",
    "bake_normal",
    "bake_curvature",
    "bake_thickness",
    "bake_lightmap",
    "paint_vertex_colors",
    "create_skeleton",
    "auto_weights",
    "transfer_weights",
    "shrinkwrap",
    "snap_to_surface",
    "check_poke_through",
    "place",
    "align",
    "check_contacts",
    "pose",
    "weights_normalize",
    "weights_limit",
    "weights_clean",
    "weights_adjust",
    "weights_mirror",
    "weights_smooth",
    "vertex_group_add",
    "vertex_group_rename",
    "vertex_group_remove",
    "vertex_group_assign",
    "vertex_group_remove_from",
    "shape_key_add",
    "shape_key_set",
    "shape_key_apply",
    "shape_key_remove",
    "shape_key_mirror",
    "keyframe",
    "sample_action",
    "delete_action",
    "constraint_add",
    "constraint_set",
    "constraint_remove",
    "constraint_bake",
    "cloth_simulate",
    "hair_generate",
    "hair_interpolate",
    "hair_trim",
    "hair_smooth",
    "hair_straighten",
    "hair_clump",
    "hair_frizz",
    "hair_curl",
    "hair_comb",
    "hair_set_attributes",
    "hair_stroke",
    "hair_cards",
    "hair_fur",
    "bisect",
    "bridge",
    "fill",
    "grid_fill",
    "dissolve",
    "limited_dissolve",
    "edge_slide",
    "vertex_slide",
    "knife",
    "knife_project",
    "shade_smooth",
    "shade_flat",
    "shade_auto_smooth",
    "mark_sharp",
    "clear_sharp",
    "weighted_normals",
    "recalculate_normals",
    "flip_normals",
    "set_normals",
    "smooth",
    "separate",
    "triangulate",
    "tris_to_quads",
    "symmetrize",
    "convex_hull",
    "remesh",
    "skin_mesh",
    "spin",
    "screw",
    "parent",
    "unparent",
    "add_empty",
    "set_transform",
    "set_origin",
    "collection",
    "make_single_user",
    "set_linked_edit",
    "scatter",
    "set_camera",
    "set_light",
    "export_obj",
    "export_ply",
    "import_ply",
    "export_3mf",
];

impl Command {
    /// Reads a command from JSON in memory, without serde's buffered copy. It
    /// accepts and refuses what deserializing the same [`serde_json::Value`]
    /// does, with the same error texts, and a program that reads its commands
    /// this way, or through [`Session`](super::Session), is smaller.
    ///
    /// A `Value` has already dropped repeated keys: the last one won.
    ///
    /// The two differ if a crate in the build turns on serde_json's
    /// `arbitrary_precision`: `from_json` then still reads numbers such as
    /// `0.10`, `1e2` or a 30-digit integer, which deserializing refuses, and
    /// it refuses a number past `f64` (`1e400`) everywhere, which
    /// deserializing keeps in a field that holds any JSON.
    pub fn from_json(v: &serde_json::Value) -> Result<Command, serde_json::Error> {
        crate::wire::from_json(v)
    }

    /// The `op` tag of this command.
    pub fn op_name(&self) -> &'static str {
        match self {
            Command::CreatePrimitive { .. } => "create_primitive",
            Command::DeleteObject { .. } => "delete_object",
            Command::RenameObject { .. } => "rename_object",
            Command::SetVisibility { .. } => "set_visibility",
            Command::Extrude { .. } => "extrude",
            Command::Subdivide { .. } => "subdivide",
            Command::Mirror { .. } => "mirror",
            Command::MergeByDistance { .. } => "merge_by_distance",
            Command::LoopCut { .. } => "loop_cut",
            Command::DeleteFaces { .. } => "delete_faces",
            Command::Decimate { .. } => "decimate",
            Command::Transform { .. } => "transform",
            Command::Bevel { .. } => "bevel",
            Command::Array { .. } => "array",
            Command::Solidify { .. } => "solidify",
            Command::AddModifier { .. } => "add_modifier",
            Command::SetModifier { .. } => "set_modifier",
            Command::RemoveModifier { .. } => "remove_modifier",
            Command::MoveModifier { .. } => "move_modifier",
            Command::ApplyModifier { .. } => "apply_modifier",
            Command::SetModifiers { .. } => "set_modifiers",
            Command::UvUnwrap { .. } => "uv_unwrap",
            Command::MarkSeam { .. } => "mark_seam",
            Command::UvPin { .. } => "uv_pin",
            Command::UvRelax { .. } => "uv_relax",
            Command::UvLightmap { .. } => "uv_lightmap",
            Command::UvStitch { .. } => "uv_stitch",
            Command::UvAlign { .. } => "uv_align",
            Command::UvTexel { .. } => "uv_texel",
            Command::UvUdim { .. } => "uv_udim",
            Command::Select { .. } => "select",
            Command::Query { .. } => "query",
            Command::ImportGltf { .. } => "import_gltf",
            Command::ImportObj { .. } => "import_obj",
            Command::ExportGlb { .. } => "export_glb",
            Command::Undo { .. } => "undo",
            Command::Redo { .. } => "redo",
            Command::SetLimits { .. } => "set_limits",
            Command::Inset { .. } => "inset",
            Command::Displace { .. } => "displace",
            Command::SetMaterial { .. } => "set_material",
            Command::Duplicate { .. } => "duplicate",
            Command::Join { .. } => "join",
            Command::Boolean { .. } => "boolean",
            Command::Checkpoint { .. } => "checkpoint",
            Command::Restore { .. } => "restore",
            Command::ListCheckpoints {} => "list_checkpoints",
            Command::DropCheckpoint { .. } => "drop_checkpoint",
            Command::Tag { .. } => "tag",
            Command::Untag { .. } => "untag",
            Command::ImportStl { .. } => "import_stl",
            Command::ExportStl { .. } => "export_stl",
            Command::Helix { .. } => "helix",
            Command::Thread { .. } => "thread",
            Command::Sweep { .. } => "sweep",
            Command::Pipe { .. } => "pipe",
            Command::Revolve { .. } => "revolve",
            Command::Loft { .. } => "loft",
            Command::Animal { .. } => "animal",
            Command::Asset { .. } => "asset",
            Command::Vehicle { .. } => "vehicle",
            Command::Garment { .. } => "garment",
            Command::CurveCreate { .. } => "curve_create",
            Command::CurveEdit { .. } => "curve_edit",
            Command::CurveToMesh { .. } => "curve_to_mesh",
            Command::CreateText { .. } => "create_text",
            Command::LoadFont { .. } => "load_font",
            Command::LoadImage { .. } => "load_image",
            Command::BakeAo { .. } => "bake_ao",
            Command::BakeNormal { .. } => "bake_normal",
            Command::BakeCurvature { .. } => "bake_curvature",
            Command::BakeThickness { .. } => "bake_thickness",
            Command::BakeLightmap { .. } => "bake_lightmap",
            Command::PaintVertexColors { .. } => "paint_vertex_colors",
            Command::GenerateTexture { .. } => "generate_texture",
            Command::CreateSkeleton { .. } => "create_skeleton",
            Command::AutoWeights { .. } => "auto_weights",
            Command::TransferWeights { .. } => "transfer_weights",
            Command::Shrinkwrap { .. } => "shrinkwrap",
            Command::SnapToSurface { .. } => "snap_to_surface",
            Command::CheckPokeThrough { .. } => "check_poke_through",
            Command::Place { .. } => "place",
            Command::Align { .. } => "align",
            Command::CheckContacts { .. } => "check_contacts",
            Command::Pose { .. } => "pose",
            Command::Bisect { .. } => "bisect",
            Command::Bridge { .. } => "bridge",
            Command::Fill { .. } => "fill",
            Command::GridFill { .. } => "grid_fill",
            Command::Dissolve { .. } => "dissolve",
            Command::LimitedDissolve { .. } => "limited_dissolve",
            Command::EdgeSlide { .. } => "edge_slide",
            Command::VertexSlide { .. } => "vertex_slide",
            Command::Knife { .. } => "knife",
            Command::KnifeProject { .. } => "knife_project",
            Command::ShapeKeyAdd { .. } => "shape_key_add",
            Command::ShapeKeySet { .. } => "shape_key_set",
            Command::ShapeKeyApply { .. } => "shape_key_apply",
            Command::ShapeKeyRemove { .. } => "shape_key_remove",
            Command::ShapeKeyMirror { .. } => "shape_key_mirror",
            Command::WeightsNormalize { .. } => "weights_normalize",
            Command::WeightsLimit { .. } => "weights_limit",
            Command::WeightsClean { .. } => "weights_clean",
            Command::WeightsAdjust { .. } => "weights_adjust",
            Command::WeightsMirror { .. } => "weights_mirror",
            Command::WeightsSmooth { .. } => "weights_smooth",
            Command::VertexGroupAdd { .. } => "vertex_group_add",
            Command::VertexGroupRename { .. } => "vertex_group_rename",
            Command::VertexGroupRemove { .. } => "vertex_group_remove",
            Command::VertexGroupAssign { .. } => "vertex_group_assign",
            Command::VertexGroupRemoveFrom { .. } => "vertex_group_remove_from",
            Command::Keyframe { .. } => "keyframe",
            Command::SampleAction { .. } => "sample_action",
            Command::DeleteAction { .. } => "delete_action",
            Command::ConstraintAdd { .. } => "constraint_add",
            Command::ConstraintSet { .. } => "constraint_set",
            Command::ConstraintRemove { .. } => "constraint_remove",
            Command::ConstraintBake { .. } => "constraint_bake",
            Command::ClothSimulate { .. } => "cloth_simulate",
            Command::HairGenerate { .. } => "hair_generate",
            Command::HairInterpolate { .. } => "hair_interpolate",
            Command::HairTrim { .. } => "hair_trim",
            Command::HairSmooth { .. } => "hair_smooth",
            Command::HairStraighten { .. } => "hair_straighten",
            Command::HairClump { .. } => "hair_clump",
            Command::HairFrizz { .. } => "hair_frizz",
            Command::HairCurl { .. } => "hair_curl",
            Command::HairComb { .. } => "hair_comb",
            Command::HairSetAttributes { .. } => "hair_set_attributes",
            Command::HairStroke { .. } => "hair_stroke",
            Command::HairCards { .. } => "hair_cards",
            Command::HairFur { .. } => "hair_fur",
            Command::ShadeSmooth { .. } => "shade_smooth",
            Command::ShadeFlat { .. } => "shade_flat",
            Command::ShadeAutoSmooth { .. } => "shade_auto_smooth",
            Command::MarkSharp { .. } => "mark_sharp",
            Command::ClearSharp { .. } => "clear_sharp",
            Command::WeightedNormals { .. } => "weighted_normals",
            Command::RecalculateNormals { .. } => "recalculate_normals",
            Command::FlipNormals { .. } => "flip_normals",
            Command::SetNormals { .. } => "set_normals",
            Command::Smooth { .. } => "smooth",
            Command::Separate { .. } => "separate",
            Command::Triangulate { .. } => "triangulate",
            Command::TrisToQuads { .. } => "tris_to_quads",
            Command::Symmetrize { .. } => "symmetrize",
            Command::ConvexHull { .. } => "convex_hull",
            Command::Remesh { .. } => "remesh",
            Command::SkinMesh { .. } => "skin_mesh",
            Command::Spin { .. } => "spin",
            Command::Screw { .. } => "screw",
            Command::Parent { .. } => "parent",
            Command::Unparent { .. } => "unparent",
            Command::AddEmpty { .. } => "add_empty",
            Command::SetTransform { .. } => "set_transform",
            Command::SetOrigin { .. } => "set_origin",
            Command::Collection { .. } => "collection",
            Command::MakeSingleUser { .. } => "make_single_user",
            Command::SetLinkedEdit { .. } => "set_linked_edit",
            Command::Scatter { .. } => "scatter",
            Command::SetCamera { .. } => "set_camera",
            Command::SetLight { .. } => "set_light",
            Command::ExportObj { .. } => "export_obj",
            Command::ExportPly { .. } => "export_ply",
            Command::ImportPly { .. } => "import_ply",
            Command::Export3mf { .. } => "export_3mf",
        }
    }
}

/// Helix / thread handedness.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Handedness {
    /// Counter-clockwise seen from above while rising (standard screws).
    Right,
    /// Clockwise seen from above while rising.
    Left,
}

/// What `helix` produces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HelixOutput {
    /// A tube object.
    Tube,
    /// Only the path points, in the result.
    Path,
}

/// `uv_unwrap` chart method.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UvMethod {
    /// Automatic charts (respecting given seams).
    Auto,
    /// Only the given seams cut.
    Seams,
    /// Planar projection charts grouped by normal direction (fast).
    Project,
}

/// `uv_unwrap` flattening.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UvFlatten {
    /// LSCM + ARAP: least stretch.
    Isometric,
    /// LSCM only: least angle distortion.
    Conformal,
}

/// `uv_udim` assignment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UvUdimAssign {
    /// Spread over `tiles`, balancing area.
    Balance,
    /// Keep each island's current tile.
    Keep,
}

/// One UDIM tile in a `uv_udim` result.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct UdimTileInfo {
    /// UDIM number (1001, 1002, ...).
    pub tile: u32,
    /// Islands in it.
    pub islands: usize,
    /// UV area / tile area.
    pub efficiency: f64,
}

/// `uv_texel` mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UvTexelMode {
    /// Report only.
    Measure,
    /// Every island gets the mean density (Blender's Average Islands Scale).
    Equalize,
    /// Every island gets `density`.
    Set,
}

/// `uv_texel` result: densities in texels per metre at `resolution`.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct TexelInfo {
    /// Layer measured.
    pub layer: String,
    /// Texture size the densities are for.
    pub resolution: u32,
    /// Islands (over all objects).
    pub islands: usize,
    /// Area-weighted mean density, texels per metre.
    pub mean: f64,
    /// Smallest island density.
    pub min: f64,
    /// Largest island density.
    pub max: f64,
    /// Coefficient of variation of the islands' densities (0 = even).
    pub cv: f64,
    /// `equalize` / `set`: `cv` before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cv_before: Option<f64>,
}

/// `uv_align` mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UvAlignMode {
    /// Rotate islands so their edges follow the axes.
    Rotate,
    /// Put UV points on one line.
    Straighten,
}

/// `uv_align` straighten axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UvAlignAxis {
    /// The axis the points spread least along.
    Auto,
    /// Same u.
    U,
    /// Same v.
    V,
}

/// `uv_lightmap` chart source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LightmapIslandsArg {
    /// Automatic low-stretch charts.
    Auto,
    /// One chart per face.
    Faces,
    /// The marked seams.
    Seams,
}

/// `uv_unwrap` speed/quality preset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UvQualityLevel {
    /// Fast; no worse than Blender's Smart UV Project on the benchmark
    /// inputs (one known packing exception, `cylinder_256x96`).
    Standard,
    /// Least stretch and fewest seams; slower.
    High,
}

/// `uv_unwrap` packing rotation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UvRotate {
    /// Keep orientation.
    None,
    /// 90 degree steps.
    Ninety,
    /// Any angle (minimum-area rectangle) plus 90 degree steps.
    Arbitrary,
}

/// What `uv_unwrap` produced (see `meshforge::uv::metrics` for definitions).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct UvInfo {
    /// Layer written.
    pub layer: String,
    /// Charts (islands).
    pub charts: usize,
    /// Interior edges that are seams.
    pub seam_edges: usize,
    /// Flipped triangles (0 in practice).
    pub flipped: usize,
    /// UV area / unit square area.
    pub pack_efficiency: f64,
    /// Normalised area-weighted L2 stretch (1 = no stretch).
    pub l2_stretch: f64,
    /// Largest normalised per-triangle stretch.
    pub max_stretch: f64,
    /// Mean corner angle error, degrees.
    pub angle_distortion_deg: f64,
    /// `uv_unwrap`: charts held by pinned UVs (left in place, not packed).
    #[serde(skip_serializing_if = "is_zero")]
    pub pinned_charts: usize,
    /// `uv_relax`: islands relaxed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relaxed_islands: Option<usize>,
    /// `uv_relax`: `l2_stretch` before relaxing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub l2_stretch_before: Option<f64>,
    /// `uv_stitch`: edges stitched and islands moved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stitched_edges: Option<usize>,
    /// `uv_stitch`: islands moved rigidly; `uv_align`: islands rotated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub moved_islands: Option<usize>,
    /// `uv_align`: face corners moved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub moved_corners: Option<usize>,
    /// `uv_lightmap`: padding kept between charts, texels at `resolution`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub padding_px: Option<f64>,
}

/// `query` `seams`: marked seams and pins of one object.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SeamsInfo {
    /// Marked seam edges.
    pub count: usize,
    /// Seam edges as vertex id pairs, in edge order (at most `limit`).
    pub edges: Vec<[u32; 2]>,
    /// Pinned corners per UV layer that has pins.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub pinned: std::collections::BTreeMap<String, usize>,
}

/// Shading state of an object, after a shading command or in `query`
/// `shading`.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ShadingInfo {
    /// Faces, edges or corners the command changed (0 in `query`).
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub changed: usize,
    /// Flat-shaded faces.
    pub flat_faces: usize,
    /// Smooth-shaded faces.
    pub smooth_faces: usize,
    /// Sharp edges.
    pub sharp_edges: usize,
    /// The object has custom normals (exported as they are).
    pub custom_normals: bool,
    /// `recalculate_normals`, `flip_normals`: faces turned over.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flipped: Option<usize>,
    /// `recalculate_normals`: connected regions looked at.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub regions: Option<usize>,
    /// `query`: edges whose two faces wind the same way (0 when consistent).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub winding_conflicts: Option<usize>,
    /// `query`: sharp edges as vertex id pairs (at most `limit`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub edges: Vec<[u32; 2]>,
}

/// What `mark_seam` / `uv_pin` changed.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct MarkInfo {
    /// Edges (seams) or corners (pins) whose flag changed.
    pub changed: usize,
    /// Marked seam edges / pinned corners of the object afterwards.
    pub total: usize,
}

/// Primitive shapes (Y-up; the grid lies in XY facing +Z).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrimitiveKind {
    /// 6 quads; `size`.
    Cube,
    /// Subdivided plane; `nx`, `ny`, `size_x`, `size_y`.
    Grid,
    /// UV sphere; `radius`, `segments`, `rings`.
    UvSphere,
    /// Cylinder along Y; `radius`, `height`, `segments`, `capped`.
    Cylinder,
    /// Cone along Y, apex up; `radius`, `height`, `segments`, `capped`.
    Cone,
    /// Torus around Y; `radius`, `minor_radius`, `segments`, `rings`.
    Torus,
    /// Capsule along Y; `radius`, `height` (tip to tip), `segments`, `rings`.
    Capsule,
    /// Ico sphere; `radius`, `subdivisions`.
    IcoSphere,
    /// Filled circle in XZ facing +Y; `radius`, `segments`, `fill`.
    Circle,
}

impl PrimitiveKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            PrimitiveKind::Cube => "cube",
            PrimitiveKind::Grid => "grid",
            PrimitiveKind::UvSphere => "uv_sphere",
            PrimitiveKind::Cylinder => "cylinder",
            PrimitiveKind::Cone => "cone",
            PrimitiveKind::Torus => "torus",
            PrimitiveKind::Capsule => "capsule",
            PrimitiveKind::IcoSphere => "ico_sphere",
            PrimitiveKind::Circle => "circle",
        }
    }
}

/// Normals written by `export_glb`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NormalsArg {
    /// Hard edges sharper than `angle_deg`, smooth elsewhere.
    Auto,
    /// One normal per face.
    Flat,
    /// Smooth everywhere.
    Smooth,
    /// Normals stored on the mesh (from an unedited import), else smooth.
    Keep,
    /// Each object's own shading (`shade_*`, `mark_sharp`, custom
    /// normals); `auto` for an object that has none. The default.
    Object,
}

/// `weighted_normals` weighting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WeightModeArg {
    /// Face area.
    FaceArea,
    /// Corner angle at the vertex.
    CornerAngle,
    /// Area times corner angle.
    FaceAreaAngle,
}

/// Fractal noise settings for `displace`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoiseArg {
    /// Seed (default 0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u32>,
    /// Peak displacement in world units (default 0.1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amplitude: Option<f32>,
    /// Features per world unit, first octave (default 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frequency: Option<f32>,
    /// Octaves 1..=8 (default 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub octaves: Option<u32>,
    /// Frequency multiplier per octave (default 2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lacunarity: Option<f32>,
    /// Amplitude multiplier per octave (default 0.5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gain: Option<f32>,
}

/// `garment` kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GarmentKindArg {
    /// Crew-neck T-shirt with set-in sleeves.
    Tshirt,
    /// The built-in dress form (a torso with short arm stubs, no head).
    DressForm,
    /// A cap crown sewn from panels and shaped on a hat block.
    Cap,
}

/// `garment` `fit` (T-shirt waist shaping).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GarmentFitArg {
    /// Straight side seams.
    Boxy,
    /// Side seams up to 1.5 cm in at the form's waist.
    Regular,
    /// Side seams up to 3 cm in at the form's waist.
    Slim,
}

/// `garment` result (kind `tshirt`). Note: the Rust `Default` gives
/// `crossings_complete` false, while serde reads a missing field as true
/// (an older reply); set it when building one by hand.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GarmentInfo {
    /// `tshirt`.
    pub kind: String,
    /// Vertices (welded).
    pub vertices: usize,
    /// Triangles.
    pub triangles: usize,
    /// Shoulder-seam vertices resting on the form: pin these.
    pub pins: Vec<u32>,
    /// Triangle size in the pattern, m.
    pub spacing: f32,
    /// 95th percentile of the edges' distance from their pattern lengths as placed.
    pub p95_strain: f32,
    /// Largest such distance.
    pub max_strain: f32,
    /// Panel names in order.
    pub panels: Vec<String>,
    /// How far each side seam comes in at the waist, m (`fit`; less than
    /// asked on a short shirt or a form with no room, with a warning).
    #[serde(default)]
    pub waist_inset: f32,
    /// Triangle pairs of the shirt passing through each other as returned
    /// (0 normally; a warning otherwise).
    #[serde(default)]
    pub crossings: usize,
    /// False when the crossing scan stopped at its cap (64 triangle-pair
    /// tests per triangle): `crossings` is then a lower bound, with a
    /// warning. Left out when true (an older reply without it reads true).
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub crossings_complete: bool,
    /// The neckline's length over its pattern length: a rib band, exempt
    /// from the 1 % size bar (about 1.15 by default on the built-in form;
    /// a warning over 1.2). 0: not reported (a reply from an older
    /// version).
    #[serde(default)]
    pub neck_stretch: f32,
    /// Cap: every pattern edge's welded vertex ids, start to end, keyed
    /// `panel.edge` (each edge's points as meshed: about the edge's length
    /// over `spacing`, so a few thousand ids in all at the largest cap).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub edges: std::collections::BTreeMap<String, Vec<u32>>,
    /// Cap: the shaped cap measured against its pattern and the head.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cap: Option<CapInfo>,
}

/// `garment` result, kind `cap`: the shaped cap against its pattern and the head (m).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CapInfo {
    /// The band's length in the pattern.
    pub pattern_circumference: f32,
    /// The band's length on the cap.
    pub circumference: f32,
    /// The band's size error: `circumference / pattern_circumference - 1`
    /// (+ stretched, - short).
    pub band_stretch: f32,
    /// The seams' worst size error: of `sewn / mean(flat_a, flat_b) - 1`
    /// over the seams, the one furthest from 0 (- sewn short).
    pub seam_stretch: f32,
    /// The hat block's height (the half spheroid with the panels' area).
    pub block_height: f32,
    /// Band to the cap's highest point.
    pub crown_height: f32,
    /// Band radius: of a round band as long as the pattern's (the band is
    /// this circle at y = 0 unless `band_shape` gave another shape).
    pub band_radius: f32,
    /// With `band_shape`: the scale its shape was given to fit the
    /// pattern's band length (1 = the size given).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub band_scale: Option<f32>,
    /// Per seam: name `panel.edge+panel.edge`, flat lengths of both edges, sewn length.
    pub seams: Vec<CapSeamInfo>,
    /// Ripple against the smooth crown: RMS and largest smooth residual (m).
    pub ripple_rms: f32,
    /// Largest smooth residual (m).
    pub ripple_max: f32,
    /// Curvature sign changes along the seams.
    pub ripple_sign_changes: usize,
    /// The head form's top above the band (m).
    pub head_top: f32,
    /// The front's stand-off: [height above the band, gap from the head
    /// form] along the front centre line (m).
    pub stand_off: Vec<[f32; 2]>,
    /// Mean distance from the head form to the crown off the band (m).
    pub head_gap_mean: f32,
    /// Largest such distance (m).
    pub head_gap_max: f32,
    /// Share of the crown within 6 mm of the head form.
    pub head_contact: f32,
    /// The same over the panels that are not front ones.
    pub back_head_contact: f32,
    /// 95th percentile of the edges' compression against their pattern
    /// lengths (`1 - length / pattern length`): how much shorter than cut
    /// the shaped crown is held.
    pub p95_compression: f32,
    /// Largest turn between consecutive segments along a seam line (degrees).
    pub seam_turn_max: f32,
    /// Mean |umbrella Laplacian along the normal| on the seam lines (m).
    pub roughness_seam: f32,
    /// The same off them (m).
    pub roughness_off_seam: f32,
    /// Per panel: its cutting line (the seam line plus the allowance), [x, y] points.
    pub cut_lines: Vec<Vec<[f32; 2]>>,
}

/// One seam of a cap.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CapSeamInfo {
    /// `panel.edge+panel.edge`.
    pub name: String,
    /// Edge a's flat length.
    pub flat_a: f32,
    /// Edge b's flat length.
    pub flat_b: f32,
    /// Length on the cap.
    pub sewn: f32,
}

/// `animal` species.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnimalSpeciesArg {
    /// A medium, short-haired dog.
    Dog,
    /// A house cat.
    Cat,
    /// A fox with a bushy tail.
    Fox,
}

/// `animal` ear shapes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EarShapeArg {
    /// Upright, pointed.
    Pointed,
    /// Upright, round tipped.
    Round,
    /// Hanging beside the cheek.
    Floppy,
}

/// `animal` coat patterns, in the second colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoatPatternArg {
    /// One colour.
    Solid,
    /// Pale belly, chest, muzzle and paws.
    Belly,
    /// Dark back.
    Saddle,
    /// Large irregular patches.
    Patches,
    /// Small spots.
    Spots,
    /// Stripes across back and legs.
    Stripes,
    /// Coloured lower legs.
    Socks,
}

/// `vehicle` styles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VehicleStyleArg {
    /// Saloon car.
    #[default]
    Car,
}

/// `vehicle` paint colour.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum VehicleColor {
    /// A colour name or `#rrggbb`.
    Name(String),
    /// Linear RGB, each 0..=1.
    Rgb([f32; 3]),
}

/// `asset` kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetKindArg {
    /// Dining chair.
    Chair,
    /// Dining table.
    Table,
    /// Wooden barrel with hoops.
    Barrel,
    /// Wooden crate.
    Crate,
    /// House.
    House,
    /// Fence.
    Fence,
    /// Street lamp.
    LampPost,
    /// Potion bottle.
    PotionBottle,
    /// Sword.
    Sword,
    /// Axe.
    Axe,
    /// Shield.
    Shield,
    /// Stool.
    Stool,
    /// Staircase.
    Staircase,
    /// Footbridge.
    Bridge,
    /// Seeded tree.
    Tree,
    /// Seeded rock.
    Rock,
    /// Treasure chest, hinged lid.
    TreasureChest,
    /// Hand lantern.
    Lantern,
    /// Rowing boat.
    Boat,
    /// Market stall.
    MarketStall,
    /// Stone well.
    Well,
}

/// `asset` outline of a table top, stool seat or shield.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShapeArg {
    /// Rectangular.
    Rect,
    /// Round (oval when the two sizes differ).
    Round,
    /// Shield: flat top, pointed bottom.
    Heater,
    /// Tree: a pine (also `pine`).
    #[serde(alias = "pine")]
    Cone,
    /// Tree: a palm.
    Palm,
}

/// `asset` house roof style.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoofArg {
    /// Two slopes, gable ends.
    Gable,
    /// Four slopes.
    Hip,
    /// Flat slab.
    Flat,
}

/// Where `shape_key_add` takes the new key's shape from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShapeKeySource {
    /// The basis: every offset 0 (edit it later through `from_object`).
    Basis,
    /// The current blend of the object's keys.
    Mix,
}

/// Keyframe interpolation (glTF's three).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterpolationArg {
    /// Straight lines (rotations: slerp).
    Linear,
    /// Hold each key until the next.
    Step,
    /// Smooth cubic spline through the keys (glTF CUBICSPLINE), tangents
    /// set from the neighbouring keys.
    Cubic,
}

/// A transform key: translation, rotation (a quaternion `[x, y, z, w]`,
/// or `euler` degrees about X, then Y, then Z) and scale; parts left out
/// are not keyed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrsArg {
    /// `[x, y, z]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translation: Option<[f32; 3]>,
    /// Quaternion `[x, y, z, w]` (4 numbers, normalised).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<Vec<f32>>,
    /// Instead of `rotation`: Euler degrees about X, then Y, then Z.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub euler: Option<[f32; 3]>,
    /// `[x, y, z]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<[f32; 3]>,
}

/// One shape key in a reply.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ShapeKeyInfo {
    /// Name.
    pub name: String,
    /// Weight.
    pub value: f32,
    /// Relative key (absent: the basis).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relative_to: Option<String>,
    /// Slider range `[min, max]`.
    pub slider: [f32; 2],
    /// Left out of the blend.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub mute: bool,
    /// Largest offset of a vertex from the basis in this key.
    pub max_offset: f32,
    /// Vertices this key moves (offset above 1e-6).
    pub moved_vertices: usize,
}

/// An object's shape keys after a shape-key command (and in `query`).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ShapeKeysInfo {
    /// Keys in order.
    pub keys: Vec<ShapeKeyInfo>,
    /// Largest distance a vertex of the current blend is from the basis.
    pub blend_max_offset: f32,
    /// `shape_key_mirror`: vertices matched to a mirror partner.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mirrored: Option<usize>,
    /// `shape_key_mirror`: vertices with no partner (kept their offset).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unmatched: Option<usize>,
}

/// An action in a reply.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ActionInfo {
    /// Name.
    pub name: String,
    /// Frames per second (for `frame`).
    pub fps: f32,
    /// Time of the last key, seconds.
    pub duration: f32,
    /// Channels (one per animated property).
    pub channels: usize,
    /// Keys over all channels.
    pub keys: usize,
    /// What it drives: `skeleton:joint`, `object` and `object:key` names.
    pub targets: Vec<String>,
    /// `sample_action`: the time sampled.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<f32>,
    /// `sample_action`: objects posed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub posed: Vec<String>,
    /// Every action in the session.
    pub actions: Vec<String>,
}

/// A coordinate axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    /// X.
    X,
    /// Y.
    Y,
    /// Z.
    Z,
}

/// What `transform` moves by default.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    /// The current selection (error if empty).
    Selection,
    /// The whole object.
    Object,
}

/// Uniform or per-axis scale.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged, expecting = "a number or an [x, y, z] array")]
pub enum ScaleArg {
    /// Same factor on all axes.
    Uniform(f32),
    /// Per-axis factors.
    PerAxis([f32; 3]),
}

impl ScaleArg {
    pub(crate) fn factors(self) -> [f32; 3] {
        match self {
            ScaleArg::Uniform(s) => [s; 3],
            ScaleArg::PerAxis(s) => s,
        }
    }
}

/// `sweep` / `pipe` scale: uniform, or `[start, end]`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged, expecting = "a number or a [start, end] array")]
pub enum SweepScale {
    /// Same scale all along.
    Uniform(f32),
    /// Scale at the start and at the end, linear in arc length.
    Ends([f32; 2]),
}

impl SweepScale {
    pub(crate) fn ends(self) -> [f32; 2] {
        match self {
            SweepScale::Uniform(s) => [s; 2],
            SweepScale::Ends(e) => e,
        }
    }
}

/// `sweep` / `pipe` tight-turn policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TightTurnsArg {
    /// Shrink the profile at too-tight turns so the surface does not fold.
    Clamp,
    /// Keep the size and warn.
    Warn,
}

/// Transform pivot.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    untagged,
    expecting = "\"centroid\", \"bbox_center\", \"origin\" or an [x, y, z] point"
)]
pub enum Pivot {
    /// A named pivot.
    Named(PivotKind),
    /// An explicit point.
    Point([f32; 3]),
}

/// Named pivots.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PivotKind {
    /// Mean of the moved vertices.
    Centroid,
    /// Centre of the moved vertices' bounding box.
    BboxCenter,
    /// World origin.
    Origin,
}

/// `transform`'s proportional editing.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proportional {
    /// Distance from the moved vertices at which the influence reaches 0
    /// (default 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<f32>,
    /// Shape of the influence (default `smooth`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub falloff: Option<FalloffShape>,
    /// Measure along the surface and leave unconnected parts alone
    /// (default false).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub connected: bool,
}

/// A falloff shape ([`crate::ops::Falloff`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FalloffShape {
    /// Smooth step.
    #[default]
    Smooth,
    /// Quarter circle.
    Sphere,
    /// Square root.
    Root,
    /// `t (2 - t)`.
    InverseSquare,
    /// Square.
    Sharp,
    /// Straight line.
    Linear,
    /// Full influence inside the radius.
    Constant,
}

impl From<FalloffShape> for crate::ops::Falloff {
    fn from(f: FalloffShape) -> Self {
        use crate::ops::Falloff as F;
        match f {
            FalloffShape::Smooth => F::Smooth,
            FalloffShape::Sphere => F::Sphere,
            FalloffShape::Root => F::Root,
            FalloffShape::InverseSquare => F::InverseSquare,
            FalloffShape::Sharp => F::Sharp,
            FalloffShape::Linear => F::Linear,
            FalloffShape::Constant => F::Constant,
        }
    }
}

/// What `bevel` acts on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BevelAffect {
    /// Bevel edges.
    #[default]
    Edges,
    /// Cut off vertices.
    Vertices,
}

/// Edges chosen by a rule (`bevel`'s `select`). On the wire this is a flat
/// object: `{"sharper_than_deg":30}`, `{"all":true}`, or
/// `{"edges":"border","of":{"tag":"top"}}`,
/// `{"edges":"between","a":{"tag":"top"},"b":{"tag":"side"}}`,
/// `{"edges":"vertical","within_deg":10}`, `{"edges":"horizontal"}`,
/// `{"edges":"boundary"}`. `of`, `a` and `b` are face selectors (the
/// `select` command's keys, e.g. `{"tag":"top"}` or `{"faces_facing":[0,1,0]}`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "EdgeSelectWire", into = "EdgeSelectWire")]
pub enum EdgeSelect {
    /// Edges whose two faces meet at more than this many degrees (0..=180).
    SharperThan(f32),
    /// Every edge.
    All,
    /// The border edges of a face region (`None`: the current face selection).
    Border(Option<Box<Selector>>),
    /// Edges with a face of region `a` on one side and of region `b` on the other.
    Between(Box<Selector>, Box<Selector>),
    /// Edges within this many degrees of the Y axis.
    Vertical(f32),
    /// Edges within this many degrees of the XZ plane.
    Horizontal(f32),
    /// Open boundary edges (one face only).
    Boundary,
}

/// The `edges` rule of an [`EdgeSelect`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeRule {
    /// Border of the face region `of`.
    Border,
    /// Between face regions `a` and `b`.
    Between,
    /// Near the Y axis.
    Vertical,
    /// Near the XZ plane.
    Horizontal,
    /// Open boundary edges.
    Boundary,
}

/// Flat JSON form of [`EdgeSelect`].
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EdgeSelectWire {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sharper_than_deg: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    all: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    edges: Option<EdgeRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    of: Option<Box<Selector>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    a: Option<Box<Selector>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    b: Option<Box<Selector>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    within_deg: Option<f32>,
}

const EDGE_SELECT_KEYS: &str = "sharper_than_deg, all, edges";

impl TryFrom<EdgeSelectWire> for EdgeSelect {
    type Error = String;
    fn try_from(w: EdgeSelectWire) -> Result<Self, String> {
        let keys: Vec<&str> = [
            ("sharper_than_deg", w.sharper_than_deg.is_some()),
            ("all", w.all.is_some()),
            ("edges", w.edges.is_some()),
        ]
        .iter()
        .filter(|k| k.1)
        .map(|k| k.0)
        .collect();
        if keys.len() != 1 {
            return Err(format!(
                "an edge selector needs exactly one of: {EDGE_SELECT_KEYS}; got {} \
                 (e.g. {{\"edges\":\"border\",\"of\":{{\"tag\":\"top\"}}}})",
                if keys.is_empty() {
                    "none".to_string()
                } else {
                    keys.join(" and ")
                }
            ));
        }
        let rule = w.edges;
        let allowed: &[&str] = match rule {
            Some(EdgeRule::Border) => &["of"],
            Some(EdgeRule::Between) => &["a", "b"],
            Some(EdgeRule::Vertical) | Some(EdgeRule::Horizontal) => &["within_deg"],
            _ => &[],
        };
        for (k, given) in [
            ("of", w.of.is_some()),
            ("a", w.a.is_some()),
            ("b", w.b.is_some()),
            ("within_deg", w.within_deg.is_some()),
        ] {
            if given && !allowed.contains(&k) {
                return Err(format!(
                    "{k} only applies to {}",
                    match k {
                        "of" => "\"edges\":\"border\"",
                        "a" | "b" => "\"edges\":\"between\"",
                        _ => "\"edges\":\"vertical\" or \"horizontal\"",
                    }
                ));
            }
        }
        let within = w.within_deg.unwrap_or(10.0);
        Ok(match (keys[0], rule) {
            ("sharper_than_deg", _) => EdgeSelect::SharperThan(w.sharper_than_deg.unwrap_or(0.0)),
            ("all", _) => {
                if w.all == Some(false) {
                    return Err("all:false selects nothing; omit it or use true".into());
                }
                EdgeSelect::All
            }
            (_, Some(EdgeRule::Border)) => EdgeSelect::Border(w.of),
            (_, Some(EdgeRule::Between)) => match (w.a, w.b) {
                (Some(a), Some(b)) => EdgeSelect::Between(a, b),
                _ => {
                    return Err(
                        "\"edges\":\"between\" needs both a and b (face selectors, e.g. \"a\":{\"tag\":\"top\"},\"b\":{\"tag\":\"side\"})"
                            .into(),
                    )
                }
            },
            (_, Some(EdgeRule::Vertical)) => EdgeSelect::Vertical(within),
            (_, Some(EdgeRule::Horizontal)) => EdgeSelect::Horizontal(within),
            _ => EdgeSelect::Boundary,
        })
    }
}

impl From<EdgeSelect> for EdgeSelectWire {
    fn from(s: EdgeSelect) -> Self {
        let mut w = EdgeSelectWire::default();
        match s {
            EdgeSelect::SharperThan(a) => w.sharper_than_deg = Some(a),
            EdgeSelect::All => w.all = Some(true),
            EdgeSelect::Border(of) => {
                w.edges = Some(EdgeRule::Border);
                w.of = of;
            }
            EdgeSelect::Between(a, b) => {
                w.edges = Some(EdgeRule::Between);
                w.a = Some(a);
                w.b = Some(b);
            }
            EdgeSelect::Vertical(d) => {
                w.edges = Some(EdgeRule::Vertical);
                w.within_deg = Some(d);
            }
            EdgeSelect::Horizontal(d) => {
                w.edges = Some(EdgeRule::Horizontal);
                w.within_deg = Some(d);
            }
            EdgeSelect::Boundary => w.edges = Some(EdgeRule::Boundary),
        }
        w
    }
}

/// Selection domain.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Domain {
    /// Face ids.
    #[default]
    Faces,
    /// Vertex ids.
    Vertices,
}

/// How a new selection combines with the current one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectMode {
    /// Replace the selection.
    #[default]
    Replace,
    /// Union.
    Add,
    /// Difference.
    Subtract,
    /// Intersection.
    Intersect,
}

impl SelectMode {
    fn is_replace(&self) -> bool {
        *self == SelectMode::Replace
    }
}

/// An axis-aligned box.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoxArg {
    /// Minimum corner.
    pub min: [f32; 3],
    /// Maximum corner.
    pub max: [f32; 3],
}

/// What a `select` command selects. On the wire this is a flat object with
/// exactly one primary key, e.g. `{"faces_facing":[0,1,0],"within_deg":10}`
/// or `{"in_box":{"min":[..],"max":[..]},"domain":"vertices"}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "SelectorWire", into = "SelectorWire")]
pub enum Selector {
    /// Faces whose normal is within `within_deg` degrees of `dir`.
    FacesFacing {
        /// Direction (need not be unit length).
        dir: [f32; 3],
        /// Cone half-angle in degrees.
        within_deg: f32,
    },
    /// Faces whose centroid, or vertices whose position, lies in a box.
    InBox {
        /// The box.
        bbox: BoxArg,
        /// Faces or vertices.
        domain: Domain,
    },
    /// Explicit face ids.
    Faces(Vec<u32>),
    /// Explicit vertex ids.
    Vertices(Vec<u32>),
    /// Every face or vertex.
    All(Domain),
    /// Clear the selection.
    None,
    /// Complement of the current selection (same domain).
    Invert,
    /// Grow the current selection by n rings (faces sharing a vertex /
    /// neighbouring vertices).
    Grow(u32),
    /// Shrink the current selection by n rings.
    Shrink(u32),
    /// Faces carrying a tag (`top`, `extruded`, `bevel`, ...).
    Tag(String),
}

const SELECTOR_KEYS: &str =
    "faces_facing, in_box, faces, vertices, all, none, invert, grow, shrink, tag";

/// Flat JSON form of [`Selector`].
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectorWire {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    faces_facing: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    within_deg: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    in_box: Option<BoxArg>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    domain: Option<Domain>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    faces: Option<Vec<u32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    vertices: Option<Vec<u32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    all: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    none: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    invert: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    grow: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    shrink: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tag: Option<String>,
}

impl TryFrom<SelectorWire> for Selector {
    type Error = String;
    fn try_from(w: SelectorWire) -> Result<Self, String> {
        let mut keys: Vec<&str> = Vec::new();
        macro_rules! has {
            ($f:ident) => {
                if w.$f.is_some() {
                    keys.push(stringify!($f));
                }
            };
        }
        has!(faces_facing);
        has!(in_box);
        has!(faces);
        has!(vertices);
        has!(all);
        has!(none);
        has!(invert);
        has!(grow);
        has!(shrink);
        has!(tag);
        if keys.len() != 1 {
            return Err(format!(
                "select needs exactly one of: {SELECTOR_KEYS}; got {}",
                if keys.is_empty() {
                    "none".to_string()
                } else {
                    keys.join(" and ")
                }
            ));
        }
        let key = keys[0];
        if w.within_deg.is_some() && key != "faces_facing" {
            return Err("within_deg only applies to faces_facing".into());
        }
        if w.domain.is_some() && !matches!(key, "in_box" | "all") {
            return Err("domain only applies to in_box and all".into());
        }
        let domain = w.domain.unwrap_or_default();
        let flag = |b: Option<bool>, k: &str| {
            if b == Some(false) {
                Err(format!("{k}:false selects nothing; omit it or use true"))
            } else {
                Ok(())
            }
        };
        Ok(match key {
            "faces_facing" => Selector::FacesFacing {
                dir: w.faces_facing.unwrap_or_default(),
                within_deg: w.within_deg.unwrap_or(10.0),
            },
            "in_box" => Selector::InBox {
                bbox: w.in_box.expect("checked"),
                domain,
            },
            "faces" => Selector::Faces(w.faces.unwrap_or_default()),
            "vertices" => Selector::Vertices(w.vertices.unwrap_or_default()),
            "all" => {
                flag(w.all, "all")?;
                Selector::All(domain)
            }
            "none" => {
                flag(w.none, "none")?;
                Selector::None
            }
            "invert" => {
                flag(w.invert, "invert")?;
                Selector::Invert
            }
            "grow" => Selector::Grow(w.grow.unwrap_or(1)),
            "tag" => Selector::Tag(w.tag.unwrap_or_default()),
            _ => Selector::Shrink(w.shrink.unwrap_or(1)),
        })
    }
}

impl From<Selector> for SelectorWire {
    fn from(s: Selector) -> Self {
        let mut w = SelectorWire::default();
        match s {
            Selector::FacesFacing { dir, within_deg } => {
                w.faces_facing = Some(dir);
                w.within_deg = Some(within_deg);
            }
            Selector::InBox { bbox, domain } => {
                w.in_box = Some(bbox);
                w.domain = Some(domain);
            }
            Selector::Faces(f) => w.faces = Some(f),
            Selector::Vertices(v) => w.vertices = Some(v),
            Selector::All(d) => {
                w.all = Some(true);
                w.domain = Some(d);
            }
            Selector::None => w.none = Some(true),
            Selector::Invert => w.invert = Some(true),
            Selector::Grow(n) => w.grow = Some(n),
            Selector::Shrink(n) => w.shrink = Some(n),
            Selector::Tag(t) => w.tag = Some(t),
        }
        w
    }
}

/// `set_transform` space.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransformSpace {
    /// Relative to the parent.
    #[default]
    Local,
    /// Scene space.
    World,
}

/// `set_origin` target.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OriginArg {
    /// A world point.
    Point([f32; 3]),
    /// A named point.
    Named(OriginKind),
}

/// Named `set_origin` targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OriginKind {
    /// Mean of the vertices.
    Centroid,
    /// Centre of the bounding box.
    BboxCenter,
    /// Centre of the bounding box's bottom.
    Bottom,
    /// The world origin.
    World,
}

/// `collection` action.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CollectionAction {
    /// Put the objects in.
    #[default]
    Add,
    /// Take them out.
    Remove,
}

/// What an edit of a linked duplicate does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkedEdit {
    /// Every object that shares the mesh changes.
    #[default]
    All,
    /// The edited object gets a mesh of its own.
    SingleUser,
}

/// `scatter` output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScatterOutput {
    /// Transforms of a mesh stored once.
    #[default]
    Instances,
    /// One mesh with every copy in it.
    Mesh,
}

/// `set_camera` projection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraProjection {
    /// Perspective.
    Perspective,
    /// Orthographic.
    Orthographic,
}

/// `set_light` kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LightKindArg {
    /// Parallel light.
    Sun,
    /// All directions from a point.
    Point,
    /// A cone.
    Spot,
}

/// How `export_glb` writes scatter instances.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstancingArg {
    /// One node per copy.
    #[default]
    Nodes,
    /// `EXT_mesh_gpu_instancing`.
    Gpu,
}

/// `export_ply` format.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlyFormatArg {
    /// Little-endian binary.
    #[default]
    Binary,
    /// Text.
    Ascii,
}

/// A transform in a reply.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct TrsInfo {
    /// Position.
    pub translate: [f32; 3],
    /// Euler degrees X then Y then Z.
    pub rotate_deg: [f32; 3],
    /// Unit quaternion `[x, y, z, w]`.
    pub quaternion: [f32; 4],
    /// Scale.
    pub scale: [f32; 3],
    /// The transform has shear these numbers leave out.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sheared: bool,
}

/// A camera or light in a reply, in the units its command takes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct DeviceInfo {
    /// Camera projection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub projection: Option<CameraProjection>,
    /// Camera: vertical field of view, degrees.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fov_deg: Option<f32>,
    /// Orthographic camera: view height.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<f32>,
    /// Camera: width over height.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aspect: Option<f32>,
    /// Camera: near plane.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub near: Option<f32>,
    /// Camera: far plane.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub far: Option<f32>,
    /// Light kind.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<LightKindArg>,
    /// Light: linear RGB.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<[f32; 3]>,
    /// Light: lux (sun) or candela.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub intensity: Option<f32>,
    /// Light: reach.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<f32>,
    /// Spot: full cone angle, degrees.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub angle_deg: Option<f32>,
    /// Spot: soft part of the cone, 0 to 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blend: Option<f32>,
}

/// An object's place in the scene (`query` with `include: ["transform"]`,
/// and what the scene commands report).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NodeInfo {
    /// `mesh`, `linked`, `instances`, `empty`, `camera`, `light`, `hair` or
    /// `curve`.
    pub kind: &'static str,
    /// Parent object.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Child objects.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<String>,
    /// Transform relative to the parent.
    pub local: TrsInfo,
    /// Transform in the scene.
    pub world: TrsInfo,
    /// Collections it is in.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub collections: Vec<String>,
    /// Objects sharing one mesh, this one included.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub users: Option<usize>,
    /// What an edit of the shared mesh does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_edit: Option<LinkedEdit>,
    /// Copies in a scatter set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instances: Option<usize>,
    /// The camera or light.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceInfo>,
}

/// `"*"`, one object name, or a list of names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum NameList {
    /// `"*"` (every object) or one name.
    One(String),
    /// Object names.
    Many(Vec<String>),
}

/// One row of a scene `query` (`"objects":"*"`): the fields `include`
/// asked for, of what export writes.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SceneRow {
    /// Object name.
    pub name: String,
    /// Hair objects: strand count (their mesh counts are empty).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strands: Option<usize>,
    /// Curve objects: spline count (they have no mesh).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub splines: Option<usize>,
    /// Hidden from export (`set_visibility`); absent when visible.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// `bbox`: `[min, max]`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bbox: Option<[[f32; 3]; 2]>,
    /// `counts`: triangles.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tris: Option<usize>,
    /// `counts`: connected shells (separate parts).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shells: Option<usize>,
    /// `volume`: enclosed volume, when closed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume: Option<f64>,
    /// `volume` / `area`: surface area.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub area: Option<f64>,
    /// `closed`, `volume`, `area`: no boundary loops.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closed: Option<bool>,
    /// `validate`: passes validation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub valid: Option<bool>,
    /// `tags`: each face tag present on the object and its face count
    /// (an object without tags gets an empty map).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tags: Option<std::collections::BTreeMap<String, usize>>,
    /// `transform`: kind, parent, transforms, collections.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<NodeInfo>,
}

/// Items a `query` can report.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryItem {
    /// Live and slot counts, shells, boundary loops.
    Counts,
    /// Bounding box.
    Bbox,
    /// The current selection.
    Selection,
    /// Per-face centroid, normal, area and vertex ids.
    Faces,
    /// Per-vertex positions.
    Vertices,
    /// Mesh validation (`valid` is accepted too).
    #[serde(alias = "valid")]
    Validate,
    /// All objects and skeletons in the session.
    Objects,
    /// The modifier stack (savable with `set_modifiers`), per-stage reports
    /// and the evaluated counts.
    Modifiers,
    /// The face tags present, with face counts.
    Tags,
    /// Volume, surface area and whether the mesh is closed (of what export
    /// writes).
    Volume,
    /// Same as `volume`.
    Area,
    /// Only `closed`: whether the mesh has no boundary loops (of what
    /// export writes).
    Closed,
    /// Marked UV seams (`mark_seam`) and pinned UV corners (`uv_pin`).
    Seams,
    /// Shading: flat faces, sharp edges, custom normals, winding conflicts.
    Shading,
    /// Kind, parent, children, local and world transform, collections.
    Transform,
}

// ---------------------------------------------------------------------------
// Results
// ---------------------------------------------------------------------------

/// Live element counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    /// Live vertices.
    pub vertices: usize,
    /// Live edges.
    pub edges: usize,
    /// Live faces.
    pub faces: usize,
}

/// A selection as reported to the caller.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SelectionInfo {
    /// Faces or vertices.
    pub domain: Domain,
    /// Number of selected elements.
    pub count: usize,
    /// Selected ids, ascending (at most [`MAX_LISTED_IDS`]).
    pub ids: Vec<u32>,
    /// True if `ids` was cut short.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

/// Longest id list put in a result; longer lists are truncated (counts stay exact).
pub const MAX_LISTED_IDS: usize = 50;

/// A bounding box as reported to the caller.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct BBox {
    /// Minimum corner.
    pub min: [f32; 3],
    /// Maximum corner.
    pub max: [f32; 3],
    /// Centre.
    pub center: [f32; 3],
    /// Extent.
    pub size: [f32; 3],
}

/// Detailed counts from `query`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct QueryCounts {
    /// Live vertices.
    pub vertices: usize,
    /// Live edges.
    pub edges: usize,
    /// Live faces.
    pub faces: usize,
    /// Triangles after triangulation.
    pub triangles: usize,
    /// Vertex slots (ids range over `0..vertex_slots`; some may be deleted).
    pub vertex_slots: usize,
    /// Face slots.
    pub face_slots: usize,
    /// Connected face shells.
    pub shells: usize,
    /// Open boundary loops (0 = closed).
    pub boundary_loops: usize,
    /// Objects with a modifier stack only: counts of the evaluated mesh
    /// (what export writes, like `bbox`). The fields above are the cage's,
    /// whose ids edits and selectors use.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evaluated: Option<EvaluatedCounts>,
}

/// Counts of an object's evaluated modifier stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct EvaluatedCounts {
    /// Vertices.
    pub vertices: usize,
    /// Edges.
    pub edges: usize,
    /// Faces.
    pub faces: usize,
    /// Triangles after triangulation.
    pub triangles: usize,
}

/// One face, from `query`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FaceInfo {
    /// Face id.
    pub id: u32,
    /// Mean of its vertices.
    pub centroid: [f32; 3],
    /// Unit normal.
    pub normal: [f32; 3],
    /// Area.
    pub area: f32,
    /// Vertex ids in loop order (CCW seen from the front).
    pub vertices: Vec<u32>,
    /// Its tags (`top`, `extruded`, ...), if any.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

/// One vertex, from `query`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct VertexInfo {
    /// Vertex id.
    pub id: u32,
    /// Position.
    pub position: [f32; 3],
}

/// Validation outcome from `query`.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ValidateInfo {
    /// True if the mesh passes every invariant and has no degenerate
    /// (zero-area) faces, zero-length edges or surfaces crossing
    /// themselves. Overlapping parts do not make it false.
    pub valid: bool,
    /// Problems found (at most 64).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
    /// Notes that leave the mesh valid (overlapping parts).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// Faces with (near) zero area.
    #[serde(skip_serializing_if = "is_zero")]
    pub zero_area_faces: usize,
    /// Some of their ids (at most 16).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub zero_area_face_ids: Vec<u32>,
    /// Edges of (near) zero length.
    #[serde(skip_serializing_if = "is_zero")]
    pub degenerate_edges: usize,
    /// Some of them, as vertex id pairs (at most 16).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub degenerate_edge_ids: Vec<[u32; 2]>,
    /// Face pairs of one connected shell that pass through each other: the
    /// surface crosses itself (an unclamped bevel, an inset folding over).
    /// An error.
    #[serde(skip_serializing_if = "is_zero")]
    pub self_intersections: usize,
    /// Some of them (at most 16), lower face id first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub self_intersection_pairs: Vec<[u32; 2]>,
    /// Face pairs of different shells that pass through each other:
    /// separate parts overlapping in one object (kitbashing). A warning:
    /// fine for games; boolean union them for one watertight surface.
    #[serde(skip_serializing_if = "is_zero")]
    pub overlapping_parts: usize,
    /// Some of them (at most 16), lower face id first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub overlapping_part_pairs: Vec<[u32; 2]>,
    /// Set when the self-intersection check was capped on a big mesh: it
    /// probed only this many of the mesh's triangles, so the count is a
    /// lower bound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub self_intersections_sampled: Option<String>,
    /// Vertex pairs of one surface (connected shell; boundary vertices
    /// left out) that sit at (almost) the same position without sharing an
    /// edge: the surface pinches onto itself (welding them would make
    /// edges with 3+ faces). A warning: `valid` stays true.
    #[serde(skip_serializing_if = "is_zero")]
    pub touching_vertices: usize,
    /// Some of them (at most 16), lower vertex id first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub touching_vertex_pairs: Vec<[u32; 2]>,
    /// The count stopped at a cap (10000 pairs, or a bounded number of
    /// tests on a mesh with many vertices in one spot): read it as "N+".
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub touching_vertices_capped: bool,
}

fn is_zero(x: &usize) -> bool {
    *x == 0
}

/// Size and extent of an object, or of an export. For an object with a
/// modifier stack, `tris`, `vertices`, `faces` and `bbox` are the evaluated
/// mesh's (what export writes) and the `cage_*` fields the object's own.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Stats {
    /// Triangles (after triangulating n-gons).
    pub tris: usize,
    /// Vertices. For `export_glb`: glTF vertices written (split at UV seams
    /// and hard edges), else live mesh vertices.
    pub vertices: usize,
    /// Live faces (objects only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub faces: Option<usize>,
    /// Bounding box (absent when empty) of what export writes: for an
    /// object with a modifier stack, the evaluated mesh.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bbox: Option<BBox>,
    /// Objects with a modifier stack only: bounding box of the object's own
    /// mesh (the cage that edits and selectors act on).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cage_bbox: Option<BBox>,
    /// Objects with a modifier stack only: triangles of the cage (`tris`
    /// is then the evaluated mesh's, like `bbox`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cage_tris: Option<usize>,
    /// Objects with a modifier stack only: live vertices of the cage.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cage_vertices: Option<usize>,
    /// Objects with a modifier stack only: live faces of the cage.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cage_faces: Option<usize>,
    /// `export_glb`: file size.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub glb_bytes: Option<usize>,
    /// `export_glb` with hair objects: line segments written (each hair
    /// object is a `LINES` primitive).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_segments: Option<usize>,
}

/// `hair_straighten` mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StraightenArg {
    /// Toward the root, then lengths restored (Blender's Straighten Hair Curves).
    Root,
    /// Toward the root-to-tip line.
    Line,
}

/// `hair_stroke` brush.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HairBrushArg {
    /// Lay strands along the stroke.
    Comb,
    /// Drag strand points along the stroke path.
    SnakeHook,
    /// Slide strands along the surface by the stroke's displacement.
    Slide,
    /// Paint a vertex group on the surface (selection paint).
    Select,
    /// Lengthen (factor > 1) or shorten.
    GrowShrink,
    /// Cut to a length.
    Cut,
    /// Pull tips toward the stroke line.
    Pinch,
    /// Raise toward the surface normal.
    Puff,
    /// Smooth.
    Smooth,
    /// Remove strands.
    Delete,
    /// Add strands.
    Add,
    /// Thin or fill toward a density.
    Density,
}

/// `hair_stroke` falloff.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FalloffArg {
    /// Smoothstep.
    Smooth,
    /// Linear.
    Linear,
    /// Constant.
    Constant,
}

/// Image channel a texture map reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelArg {
    /// Red.
    R,
    /// Green.
    G,
    /// Blue.
    B,
    /// Alpha.
    A,
    /// Rec. 709 luma (grey images: the grey value).
    Luma,
}

/// A texture groom map: an image (from `load_image`) sampled at each
/// strand root through a UV layer of the hair's surface.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextureMaskArg {
    /// Image name (PNG, from `load_image` or an import); required.
    #[serde(default)]
    pub image: String,
    /// Channel read (default luma).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<ChannelArg>,
    /// UV set of the surface, 0..=7 (default 0: `uv0`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uv: Option<u32>,
    /// Use 1 - value (default false).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invert: Option<bool>,
}

/// A flow (direction) map: an image (from `load_image`) in the surface's
/// UV layout; red is the flow along +u, green up the image (-v), each as
/// `0.5 + 0.5 x component`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlowTextureArg {
    /// Image name (PNG, from `load_image` or an import); required.
    #[serde(default)]
    pub image: String,
    /// UV set of the surface, 0..=7 (default 0: `uv0`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uv: Option<u32>,
}

/// A point on a mesh face: weights per face corner.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SurfacePointArg {
    /// Face id.
    pub face: u32,
    /// One weight per face corner (in the face's corner order), sum 1.
    pub weights: Vec<f32>,
}

/// `hair_stroke` result: what the stroke changed.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct StrokeInfo {
    /// Strands inside the brush.
    pub touched: usize,
    /// Strands added.
    pub added: usize,
    /// Strands removed.
    pub removed: usize,
}

/// One spline of `curve_create` and `curve_edit`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SplineArg {
    /// Points `[[x, y, z], ...]`.
    pub points: Vec<[f32; 3]>,
    /// `bezier` (default), `poly` or `nurbs`.
    #[serde(default, rename = "type")]
    pub kind: crate::curve::SplineType,
    /// The end joins the start (default false).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cyclic: bool,
    /// Bezier: handle type of both sides, one for all points or one per
    /// point (default `auto`; `free` when `left` or `right` is given).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handles: Option<HandleArg>,
    /// Bezier: handle type of the right side where it differs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handles_right: Option<HandleArg>,
    /// Bezier: handle positions towards the previous point, one per point
    /// (read for `free` and `aligned`; missing: mirrors `right`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<Vec<[f32; 3]>>,
    /// Bezier: handle positions towards the next point.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<Vec<[f32; 3]>>,
    /// Turn about the curve per point, degrees (default 0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tilt_deg: Option<Vec<f32>>,
    /// Size factor per point (default 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<Vec<f32>>,
    /// NURBS: weight per point (default 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weights: Option<Vec<f32>>,
    /// NURBS: order, 2..=6 (default 4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<u32>,
    /// NURBS, open: reach the first and last point (default true).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<bool>,
    /// Segments per span (default: the curve's `resolution`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<u32>,
}

/// One handle type for every point, or one per point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    untagged,
    expecting = "a handle type (auto, vector, aligned, free) or an array of them"
)]
pub enum HandleArg {
    /// Every point.
    All(crate::curve::HandleType),
    /// One per point.
    PerPoint(Vec<crate::curve::HandleType>),
}

/// One point change of `curve_edit`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurvePointArg {
    /// Point index in its spline.
    pub index: u32,
    /// Move the point here (its handles move along).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<[f32; 3]>,
    /// Or move it by this much.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<[f32; 3]>,
    /// Left handle position (an automatic handle becomes `free`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<[f32; 3]>,
    /// Right handle position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<[f32; 3]>,
    /// Handle type of both sides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handles: Option<crate::curve::HandleType>,
    /// Handle type of the right side where it differs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handles_right: Option<crate::curve::HandleType>,
    /// Tilt in degrees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tilt_deg: Option<f32>,
    /// Size factor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<f32>,
    /// NURBS weight.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<f32>,
}

/// A curve object's summary (`curve` in results).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct CurveInfo {
    /// Length of all splines together.
    pub length: f32,
    /// Number of splines.
    pub spline_count: usize,
    /// The first 16 splines.
    pub splines: Vec<SplineInfo>,
    /// A 2D curve.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub flat: bool,
    /// How frames turn.
    pub twist: crate::curve::TwistMode,
}

/// One spline in a [`CurveInfo`].
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SplineInfo {
    /// `bezier`, `poly` or `nurbs`.
    #[serde(rename = "type")]
    pub kind: crate::curve::SplineType,
    /// Control points.
    pub points: usize,
    /// The end joins the start.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub cyclic: bool,
    /// Arc length.
    pub length: f32,
}

/// A hair object's summary (`hair` in results).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct HairInfo {
    /// `guides` (from `hair_generate`) or `children` (from `hair_interpolate`).
    pub kind: String,
    /// Strands.
    pub strands: usize,
    /// Points of all strands.
    pub points: usize,
    /// Points per strand when every strand has the same count.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub points_per_strand: Option<u32>,
    /// The mesh the roots are attached to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    /// Children: the guide hair object they were made from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guides: Option<String>,
    /// Strand length `[min, mean, max]`.
    pub length: [f32; 3],
    /// Root and tip radius (of the first strand; `width` per strand in
    /// the data model).
    pub radius: [f32; 2],
    /// Whether melanin or colour attributes are set.
    pub colored: bool,
}

/// `hair_cards` result: one entry per level of detail.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct HairCardsInfo {
    /// Strands used.
    pub strands: u32,
    /// Strands skipped (fewer than 2 points or zero length).
    pub skipped: u32,
    /// The level objects, finest first.
    pub objects: Vec<String>,
    /// Cards per level.
    pub cards: Vec<u32>,
    /// Triangles per level.
    pub triangles: Vec<u32>,
    /// Atlas grid `[columns, rows]` the UVs use.
    pub atlas_grid: [u32; 2],
    /// With `bake`: the material every level uses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
    /// With `bake`: the baked images (colour + alpha, flow, data).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
}

/// `hair_fur` result.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct HairFurInfo {
    /// The objects made: shells, then fins (when made).
    pub objects: Vec<String>,
    /// Shell layers.
    pub layers: u32,
    /// Alpha cutoff of each layer, innermost first.
    pub cutoffs: Vec<f32>,
    /// Triangles: shells (all layers), fins.
    pub triangles: [u32; 2],
    /// Materials: one per layer, then the fins'.
    pub materials: Vec<String>,
    /// Images: the shell texture, then the fin texture.
    pub images: Vec<String>,
}

/// Session limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Limits {
    /// Largest face count an op may produce for one object.
    pub max_faces: u64,
    /// Largest face count of all objects together.
    pub max_total_faces: u64,
    /// Faces of all objects now (objects with modifiers count with their
    /// predicted evaluated size).
    pub total_faces: u64,
}

/// A material of the session (glTF PBR metallic-roughness, with optional
/// texture maps that name images from `load_image` or an import).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MaterialInfo {
    /// Unique name.
    pub name: String,
    /// Index in the session's material list (what the face `material`
    /// layer stores).
    pub index: usize,
    /// Linear RGBA.
    pub color: [f32; 4],
    /// 0..=1.
    pub metallic: f32,
    /// 0..=1.
    pub roughness: f32,
    /// Base colour map.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_color_texture: Option<TextureSlot>,
    /// Metallic-roughness map.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metallic_roughness_texture: Option<TextureSlot>,
    /// Normal map.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal_texture: Option<TextureSlot>,
    /// Occlusion map.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occlusion_texture: Option<TextureSlot>,
    /// Emissive map.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emissive_texture: Option<TextureSlot>,
    /// Anisotropy direction map (`KHR_materials_anisotropy`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anisotropy_texture: Option<TextureSlot>,
    /// Anisotropy strength (absent: 1 with a map, else 0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anisotropy_strength: Option<f32>,
    /// Anisotropy rotation, radians (absent: 0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anisotropy_rotation: Option<f32>,
    /// Linear emissive colour (absent = black).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emissive: Option<[f32; 3]>,
    /// `KHR_materials_emissive_strength` (absent = 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emissive_strength: Option<f32>,
    /// Alpha mode (absent: `blend` when alpha < 1, else opaque).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alpha_mode: Option<AlphaModeArg>,
    /// Alpha cutoff for `mask` (absent = 0.5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alpha_cutoff: Option<f32>,
    /// Both sides rendered.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub double_sided: bool,
    /// Other glTF material extensions kept from an import, verbatim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extensions: Option<serde_json::Map<String, serde_json::Value>>,
}

/// One object in an `objects` listing.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ObjectSummary {
    /// Name.
    pub name: String,
    /// Live counts.
    pub counts: Counts,
    /// Skeleton name if skinned.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skeleton: Option<String>,
    /// Selected element count.
    pub selected: usize,
    /// Hair objects: strand count.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strands: Option<usize>,
    /// Curve objects: spline count.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub splines: Option<usize>,
    /// Hidden from export (`set_visibility`); absent when visible.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// `linked`, `instances`, `empty`, `camera` or `light` (absent for a
    /// plain mesh).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<&'static str>,
    /// Parent object.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Collections it is in.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub collections: Vec<String>,
}

/// One skeleton in an `objects` listing.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SkeletonSummary {
    /// Name.
    pub name: String,
    /// Bone count.
    pub bones: usize,
}

/// An object's modifier stack as reported to the caller.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ModifiersInfo {
    /// The stack definition (feed it to `set_modifiers` to restore it).
    pub stack: Vec<crate::modifiers::ModifierEntry>,
    /// What each modifier did in the last evaluation, in order.
    pub stages: Vec<crate::modifiers::StageInfo>,
    /// Counts of the evaluated mesh (what the preview and export show).
    pub evaluated: Counts,
}

/// Output of `query`.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct QueryOutput {
    /// Scene table (`"objects":"*"`, or no `object`): one row per object.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scene: Option<Vec<SceneRow>>,
    /// Objects in the session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub objects: Option<Vec<ObjectSummary>>,
    /// Skeletons in the session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skeletons: Option<Vec<SkeletonSummary>>,
    /// Counts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub counts: Option<QueryCounts>,
    /// Bounding box (absent for an empty mesh) of what export writes: the
    /// evaluated mesh when the object has a modifier stack.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bbox: Option<BBox>,
    /// Objects with a modifier stack only: bounding box of the cage (the
    /// object's own mesh, which edits and selectors act on).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cage_bbox: Option<BBox>,
    /// `bbox` of a posed object: its pose, with the posed box, volume and
    /// `closed` (`bbox` above stays the bind pose's).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pose: Option<PoseInfo>,
    /// The object's shape keys (only when it has some).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shape_keys: Option<ShapeKeysInfo>,
    /// The object's rig constraints (only when it has some).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub constraints: Option<ConstraintsInfo>,
    /// What an object made by `animal` was made from (only for one).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub animal: Option<super::animal_cmd::AnimalMade>,
    /// Actions in the session (scene query, only when there are some).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<String>>,
    /// Current selection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection: Option<SelectionInfo>,
    /// Face details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub faces: Option<Vec<FaceInfo>>,
    /// Vertex details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vertices: Option<Vec<VertexInfo>>,
    /// Validation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub validate: Option<ValidateInfo>,
    /// Modifier stack.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modifiers: Option<ModifiersInfo>,
    /// Face tags present on the object, with how many faces carry each.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tags: Option<std::collections::BTreeMap<String, usize>>,
    /// Marked UV seams and pins (`"include":["seams"]`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seams: Option<SeamsInfo>,
    /// Shading state (`"include":["shading"]`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shading: Option<ShadingInfo>,
    /// `volume` / `area`: enclosed volume, of what export writes, only when
    /// `closed`. Signed: negative when the faces point inwards. Shells are
    /// summed, so overlapping shells count their shared space twice.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume: Option<f64>,
    /// `volume` / `area`: total surface area, of what export writes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub area: Option<f64>,
    /// `volume` / `area`: true when the mesh has no boundary loops (no
    /// boundary edges: watertight), of what export writes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closed: Option<bool>,
    /// True if `faces` or `vertices` hit `limit`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// One-object query: the object is hidden from export
    /// (`set_visibility`); absent when visible.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// `transform`: kind, parent, transforms, collections.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<NodeInfo>,
}

/// One named checkpoint.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct CheckpointInfo {
    /// Name.
    pub name: String,
    /// Objects it holds.
    pub objects: usize,
    /// Approximate bytes only this checkpoint holds (objects it shares with
    /// another checkpoint are not counted): what `drop_checkpoint` frees.
    pub bytes: usize,
}

/// The checkpoint store (`checkpoint`, `restore`, `list_checkpoints`,
/// `drop_checkpoint`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct CheckpointsInfo {
    /// Checkpoints, oldest first.
    pub list: Vec<CheckpointInfo>,
    /// Approximate bytes held by all checkpoints (shared objects once).
    pub bytes: usize,
    /// The memory cap (`SessionOptions::checkpoint_memory_cap`).
    pub memory_cap: usize,
    /// The most checkpoints kept (`SessionOptions::max_checkpoints`).
    pub max_checkpoints: usize,
}

/// What an import read and repaired (`import_stl`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ImportInfo {
    /// `binary` or `ascii`.
    pub format: String,
    /// Triangles in the file.
    pub triangles: usize,
    /// Vertices after welding.
    pub vertices: usize,
    /// True when the result is a closed shell that needed no repair.
    pub watertight: bool,
    /// Degenerate triangles dropped.
    pub degenerate: usize,
    /// Edges used by 3+ triangles or with flipped winding (cut).
    pub nonmanifold_edges: usize,
    /// Vertices split where shells touch at a point.
    pub split_vertices: usize,
    /// Open boundary edges.
    pub boundary_edges: usize,
}

/// Undo/redo stack depths after a command.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct HistoryInfo {
    /// Steps that can be undone.
    pub undo: usize,
    /// Steps that can be redone.
    pub redo: usize,
}

/// What a command did. Fields that do not apply are omitted from JSON.
///
/// Element ids are stable: deleting never renumbers, and new elements get
/// fresh ids, so ids from earlier results stay valid unless `renumbered`.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct CommandResult {
    /// The command's `op`.
    pub op: String,
    /// The object the command acted on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object: Option<String>,
    /// Objects added.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub created_objects: Vec<String>,
    /// Objects removed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub deleted_objects: Vec<String>,
    /// Objects whose geometry changed (redraw these).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changed_objects: Vec<String>,
    /// `set_visibility`: whether `object` is now hidden from export.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    /// Ids of faces created.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub new_faces: Vec<u32>,
    /// Ids of vertices created.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub new_vertices: Vec<u32>,
    /// Ids of faces deleted.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub deleted_faces: Vec<u32>,
    /// Ids of vertices deleted.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub deleted_vertices: Vec<u32>,
    /// True if an id list above was cut at [`MAX_LISTED_IDS`].
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ids_truncated: bool,
    /// Full lengths of the id lists above that were cut (keys
    /// `new_faces`, `new_vertices`, `deleted_faces`, `deleted_vertices`).
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub id_counts: std::collections::BTreeMap<String, usize>,
    /// Number of vertices moved (`transform`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub moved_vertices: Option<usize>,
    /// True if the op renumbered ids (old ids are no longer valid).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub renumbered: bool,
    /// Live counts of `object` after the command.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub counts: Option<Counts>,
    /// Selection of `object` after the command.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection: Option<SelectionInfo>,
    /// Modifier stack of `object` after a modifier command.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modifiers: Option<ModifiersInfo>,
    /// `query` output.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<QueryOutput>,
    /// `uv_unwrap` / `uv_relax` output.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uv: Option<UvInfo>,
    /// `uv_udim`: the tiles used.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub udim: Option<Vec<UdimTileInfo>>,
    /// `uv_texel`: texel density.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub texel: Option<TexelInfo>,
    /// `mark_seam`: seams changed and marked afterwards.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seams: Option<MarkInfo>,
    /// The shading commands (`shade_*`, `mark_sharp`, `clear_sharp`,
    /// `weighted_normals`, `set_normals`, `recalculate_normals`,
    /// `flip_normals`): the object's shading afterwards.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shading: Option<ShadingInfo>,
    /// `uv_pin`: corners changed and pinned afterwards.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pins: Option<MarkInfo>,
    /// `bevel` of edges: how many edges the target matched and were
    /// bevelled (so a selector that caught more than meant shows).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edges: Option<usize>,
    /// `import_stl`: what was read and repaired.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub import: Option<ImportInfo>,
    /// `helix` with `"output":"path"`: the path points, start to end.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub points: Option<Vec<[f32; 3]>>,
    /// `helix`: the path length.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path_length: Option<f32>,
    /// `export_stl`: the binary STL, base64.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stl_base64: Option<String>,
    /// `export_stl`: size of the STL in bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stl_bytes: Option<usize>,
    /// `export_glb` output, base64.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub glb_base64: Option<String>,
    /// `export_glb` output size in bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub glb_bytes: Option<usize>,
    /// `export_glb`: the `path` the caller asked to write to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Triangles, vertices, faces and bounding box of `object`, or of the
    /// exported file (plus `glb_bytes`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stats: Option<Stats>,
    /// `set_limits`: the limits now in force.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limits: Option<Limits>,
    /// `set_material`: the material assigned.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub material: Option<MaterialInfo>,
    /// `set_material`: faces assigned.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assigned_faces: Option<usize>,
    /// Checkpoint commands: the checkpoints after the command.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkpoints: Option<CheckpointsInfo>,
    /// `tag` / `untag`: faces that gained / lost the tag.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tagged_faces: Option<usize>,
    /// `create_text`: glyphs, lines and size of the text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<TextInfo>,
    /// `load_font`: the font loaded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<FontInfo>,
    /// `load_image`: the image loaded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<ImageInfo>,
    /// `bake_lightmap`: the lightmaps stored.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lightmap: Option<LightmapInfo>,
    /// `bake_ao`: what was baked (the image is in `image`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bake: Option<BakeInfo>,
    /// `paint_vertex_colors`: face corners painted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub painted_corners: Option<usize>,
    /// `generate_texture`: the maps made.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub texture: Option<super::texgen_cmd::TextureInfo>,
    /// `animal`: what was built.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub creature: Option<super::animal_cmd::CreatureInfo>,
    /// `create_skeleton`, and `auto_weights` with inline joints: the new skeleton.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skeleton: Option<SkeletonInfo>,
    /// `auto_weights` / `transfer_weights`: what was weighted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skin: Option<SkinInfo>,
    /// Weight-editing commands (`weights_*`, `vertex_group_*`): what changed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weights: Option<WeightsInfo>,
    /// `shrinkwrap`: what moved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fit: Option<FitInfo>,
    /// `cloth_simulate`: how the simulation went.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cloth: Option<ClothInfo>,
    /// `garment` (kind `tshirt`): the sewn garment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub garment: Option<GarmentInfo>,
    /// `snap_to_surface`: where the part went.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snap: Option<SnapInfo>,
    /// `check_poke_through`: where the objects pass through each other.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub poke_through: Option<PokeInfo>,
    /// `place` / `align`: the move.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placement: Option<PlacementInfo>,
    /// `check_contacts`: the contact graph and floating objects.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contacts: Option<ContactsInfo>,
    /// `pose`: the object's pose now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pose: Option<PoseInfo>,
    /// Shape-key commands: the object's shape keys now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shape_keys: Option<ShapeKeysInfo>,
    /// `keyframe`, `sample_action`, `delete_action`, `import_gltf`: the
    /// action (`delete_action`: what is left in `actions`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<ActionInfo>,
    /// Constraint commands: the object's rig constraints now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub constraints: Option<ConstraintsInfo>,
    /// `convex_hull`: what the hull is made of.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hull: Option<HullInfo>,
    /// Labels of the commands undone (`undo`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reverted: Vec<String>,
    /// Labels of the commands re-applied (`redo`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reapplied: Vec<String>,
    /// Undo/redo depth.
    pub history: HistoryInfo,
    /// Face tags `object` has now that it did not have before the command
    /// (select them with `{"tag":name}`). `create_primitive` leaves its
    /// documented positional tags out, to keep replies short.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub new_tags: Vec<String>,
    /// `sweep` / `pipe`: face id ranges `[first, count]` by part (`side`,
    /// `inner` for a hollow pipe, `cap_start`, `cap_end`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub face_groups: Option<std::collections::BTreeMap<String, [u32; 2]>>,
    /// Whether a built shape is closed (watertight).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closed: Option<bool>,
    /// `hair_*` and `query` of a hair object: what the hair object holds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hair: Option<HairInfo>,
    /// `curve_create`, `curve_edit` and `query` of a curve object.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curve: Option<CurveInfo>,
    /// `hair_stroke`: strands touched, added and removed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stroke: Option<StrokeInfo>,
    /// `hair_cards`: the levels made.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hair_cards: Option<HairCardsInfo>,
    /// `hair_fur`: the shells and fins made.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hair_fur: Option<HairFurInfo>,
    /// Non-fatal notes.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// Scene commands: the object's place in the scene.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<NodeInfo>,
    /// `scatter`: copies made.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instances: Option<usize>,
    /// `export_obj`, `export_ply`, `export_3mf`: size of the file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_bytes: Option<usize>,
    /// `export_obj`, `export_ply`, `export_3mf`: the file, base64.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_base64: Option<String>,
    /// `export_obj`: the material library, base64.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mtl_base64: Option<String>,
    /// `export_obj`: the library's file name, as the OBJ's `mtllib` line
    /// has it; write the library under this name beside the OBJ.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mtl_name: Option<String>,
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// Why a command failed. A failed command changes nothing. Serialized with a
/// `"code"` tag plus a human/LLM-readable `"message"`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum CommandError {
    /// The input was not valid JSON or not a valid command.
    Parse {
        /// Parser message (names the bad field or op).
        detail: String,
        /// Path of the offending key, dotted for nested keys (`noise.seed`,
        /// `select.faces_facing`), when it can be told; `op` for an unknown
        /// op.
        #[serde(skip_serializing_if = "Option::is_none")]
        field: Option<String>,
        /// The type that key takes (the schema's vocabulary: `int`,
        /// `number[3]`, `object`, ...), when known.
        #[serde(skip_serializing_if = "Option::is_none")]
        expected: Option<String>,
    },
    /// No object has this name.
    UnknownObject {
        /// Requested name.
        name: String,
        /// Existing names.
        available: Vec<String>,
    },
    /// An object with this name exists already.
    ObjectExists {
        /// The name.
        name: String,
    },
    /// A face id is out of range or deleted.
    FaceNotFound {
        /// Object.
        object: String,
        /// The bad id.
        face: u32,
        /// Live faces.
        faces: usize,
        /// Face slots (ids are `< face_slots`).
        face_slots: usize,
    },
    /// A vertex id is out of range or deleted.
    VertexNotFound {
        /// Object.
        object: String,
        /// The bad id.
        vertex: u32,
        /// Live vertices.
        vertices: usize,
        /// Vertex slots.
        vertex_slots: usize,
    },
    /// Two vertex ids do not share an edge.
    EdgeNotFound {
        /// Object.
        object: String,
        /// The vertex pair.
        edge: [u32; 2],
    },
    /// The command needs a selection (or explicit ids) and there is none.
    EmptySelection {
        /// Object.
        object: String,
        /// The domain the command needs.
        needed: Domain,
        /// The domain of the current selection.
        current: Domain,
    },
    /// An argument has an invalid value.
    InvalidArgument {
        /// Field name.
        field: String,
        /// What is wrong.
        reason: String,
        /// The accepted values, e.g. `3..=4096` or `> 0`.
        #[serde(skip_serializing_if = "Option::is_none")]
        valid_range: Option<String>,
        /// What to do instead.
        #[serde(skip_serializing_if = "Option::is_none")]
        hint: Option<String>,
    },
    /// The command would make more faces than the session's `max_faces`
    /// (one object), or `max_total_faces` (all objects together).
    /// Checked before anything is allocated; nothing changed.
    BudgetExceeded {
        /// The op.
        op: String,
        /// Predicted face count of the object the op would produce (with
        /// `limit_kind: "total"`: of the whole session afterwards).
        estimated_faces: u64,
        /// The session limit (`set_limits` changes it).
        limit: u64,
        /// Which limit was hit: `"object"` for the per-object `max_faces`,
        /// `"total"` for the session-wide `max_total_faces`; `"weights"`,
        /// for hair `"hair_points"` / `"hair_points_total"` (then
        /// `estimated_faces` counts strand points), `"objects"` for
        /// `separate` (objects it would create) and `"triangulate_work"`
        /// (corner work of big non-convex n-gons).
        #[serde(skip_serializing_if = "Option::is_none")]
        limit_kind: Option<String>,
        /// The argument that drives the count, if one does.
        #[serde(skip_serializing_if = "Option::is_none")]
        field: Option<String>,
        /// What to change.
        hint: String,
    },
    /// The edit op exists in the API but is not wired to the kernel yet.
    NotImplemented {
        /// The op.
        op: String,
    },
    /// The op exists in the API but this build of meshforge was compiled
    /// without the cargo feature it needs. Nothing changed.
    UnsupportedOp {
        /// The op.
        op: String,
        /// The cargo feature that provides it.
        feature: String,
        /// What to do instead.
        hint: String,
    },
    /// An edit op refused the input.
    OpFailed {
        /// The op.
        op: String,
        /// The kernel's reason.
        reason: String,
    },
    /// A check command's `require` was not met (`check_contacts`). Nothing
    /// changed; `failures` say what to fix, each with a `fix` command.
    CheckFailed {
        /// The op.
        op: String,
        /// What failed.
        reason: String,
        /// One entry per failing object or pair, at most 100: with more
        /// floating objects, those with a fix first.
        failures: Vec<CheckFailure>,
        /// How many there are, if `failures` does not list them all.
        #[serde(skip_serializing_if = "Option::is_none")]
        failures_total: Option<usize>,
        /// What to do.
        hint: String,
    },
    /// Import failed.
    Import {
        /// `gltf`, `obj` or `stl`.
        format: String,
        /// Decoder message.
        reason: String,
    },
    /// Export failed.
    Export {
        /// Encoder message.
        reason: String,
    },
    /// No checkpoint has this name.
    UnknownCheckpoint {
        /// Requested name.
        name: String,
        /// Existing checkpoint names.
        available: Vec<String>,
    },
    /// A new checkpoint would go over the checkpoint memory cap or count.
    /// Named checkpoints are never dropped automatically; nothing changed.
    CheckpointLimit {
        /// The checkpoint that was asked for.
        name: String,
        /// `"memory"` (bytes) or `"count"` (checkpoints).
        limit_kind: String,
        /// Bytes (or checkpoints) the store would hold with it.
        would_hold: usize,
        /// The cap.
        limit: usize,
        /// Existing checkpoints, largest first, to pick one to drop.
        checkpoints: Vec<CheckpointInfo>,
    },
    /// `undo` with an empty undo history.
    NothingToUndo,
    /// `redo` with an empty redo history.
    NothingToRedo,
    /// A kernel invariant broke (a bug); the command was rolled back.
    Internal {
        /// Details.
        reason: String,
    },
}

/// Ops that exist in the API but need a cargo feature: `(op, feature)`.
pub const FEATURE_GATED_OPS: &[(&str, &str)] = &[
    ("boolean", "boolean"),
    ("uv_unwrap", "uv"),
    ("uv_pin", "uv"),
    ("uv_relax", "uv"),
    ("uv_lightmap", "uv"),
    ("uv_stitch", "uv"),
    ("uv_align", "uv"),
    ("uv_texel", "uv"),
    ("uv_udim", "uv"),
    ("decimate", "decimate"),
    ("load_font", "ttf"),
    ("bake_ao", "bake"),
    ("bake_normal", "bake"),
    ("bake_curvature", "bake"),
    ("bake_thickness", "bake"),
    ("bake_lightmap", "bake"),
    ("auto_weights", "weights"),
    ("transfer_weights", "weights"),
    ("generate_texture", "texgen"),
    ("animal", "decimate, uv and weights"),
];

/// Whether each [`FEATURE_GATED_OPS`] entry is compiled in (same order).
const FEATURE_GATED_ON: &[bool] = &[
    cfg!(feature = "boolean"),
    cfg!(feature = "uv"),
    cfg!(feature = "uv"),
    cfg!(feature = "uv"),
    cfg!(feature = "uv"),
    cfg!(feature = "uv"),
    cfg!(feature = "uv"),
    cfg!(feature = "uv"),
    cfg!(feature = "uv"),
    cfg!(feature = "decimate"),
    cfg!(feature = "ttf"),
    cfg!(feature = "bake"),
    cfg!(feature = "bake"),
    cfg!(feature = "bake"),
    cfg!(feature = "bake"),
    cfg!(feature = "bake"),
    cfg!(feature = "weights"),
    cfg!(feature = "weights"),
    cfg!(feature = "texgen"),
    cfg!(all(feature = "decimate", feature = "uv", feature = "weights")),
];

/// The cargo feature `op` needs if this build was compiled without it
/// (`None` when the op is available). Such ops still parse; applying one
/// answers `unsupported_op`, and `ops_schema` lists it under `unavailable_ops`.
pub fn unavailable_feature(op: &str) -> Option<&'static str> {
    FEATURE_GATED_OPS
        .iter()
        .zip(FEATURE_GATED_ON)
        .find(|((o, _), _)| *o == op)
        .and_then(|(&(_, f), &on)| (!on).then_some(f))
}

impl CommandError {
    /// An `unsupported_op` for an op whose cargo feature is off.
    pub(crate) fn unsupported(op: &str, feature: &str) -> Self {
        CommandError::UnsupportedOp {
            op: op.into(),
            feature: feature.into(),
            hint: format!(
                "use a meshforge build with the '{feature}' feature (the default and full wasm builds have it)"
            ),
        }
    }

    pub(crate) fn invalid(field: &str, reason: impl Into<String>) -> Self {
        CommandError::InvalidArgument {
            field: field.into(),
            reason: reason.into(),
            valid_range: None,
            hint: None,
        }
    }

    /// An `invalid_argument` with the accepted range and a hint.
    pub(crate) fn invalid_with(
        field: &str,
        reason: impl Into<String>,
        valid_range: impl Into<String>,
        hint: impl Into<String>,
    ) -> Self {
        let hint: String = hint.into();
        CommandError::InvalidArgument {
            field: field.into(),
            reason: reason.into(),
            valid_range: Some(valid_range.into()),
            hint: (!hint.is_empty()).then_some(hint),
        }
    }
}

fn list(names: &[String]) -> String {
    if names.is_empty() {
        "the session has no objects".into()
    } else {
        format!("objects: {}", names.join(", "))
    }
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CommandError::Parse {
                detail,
                field,
                expected,
            } => {
                write!(f, "invalid command: ")?;
                // When `expected` lists the values, the parser's own
                // ", expected ..." tail would say it twice.
                let detail = match (expected, detail.find(", expected")) {
                    (Some(t), Some(i)) if t.starts_with("one of ") => &detail[..i],
                    _ => detail.as_str(),
                };
                match field {
                    Some(k) if !detail.contains(&format!("`{k}`")) => write!(f, "{k}: {detail}")?,
                    _ => write!(f, "{detail}")?,
                }
                if let Some(t) = expected {
                    write!(f, " (expected {t})")?;
                }
                Ok(())
            }
            CommandError::UnknownObject { name, available } => {
                write!(f, "object '{name}' does not exist; {}", list(available))
            }
            CommandError::ObjectExists { name } => write!(
                f,
                "object '{name}' already exists; pick another name or delete_object it first"
            ),
            CommandError::FaceNotFound {
                object,
                face,
                faces,
                face_slots,
            } => {
                if faces == face_slots {
                    write!(
                        f,
                        "face {face} does not exist; mesh '{object}' has {faces} faces (ids 0..{})",
                        faces.saturating_sub(1)
                    )
                } else {
                    write!(
                        f,
                        "face {face} does not exist; mesh '{object}' has {faces} faces with ids below {face_slots} (some ids were deleted; query faces to list them)"
                    )
                }
            }
            CommandError::VertexNotFound {
                object,
                vertex,
                vertices,
                vertex_slots,
            } => {
                if vertices == vertex_slots {
                    write!(
                        f,
                        "vertex {vertex} does not exist; mesh '{object}' has {vertices} vertices (ids 0..{})",
                        vertices.saturating_sub(1)
                    )
                } else {
                    write!(
                        f,
                        "vertex {vertex} does not exist; mesh '{object}' has {vertices} vertices with ids below {vertex_slots} (some ids were deleted)"
                    )
                }
            }
            CommandError::EdgeNotFound { object, edge } => write!(
                f,
                "vertices {} and {} of '{object}' are not joined by an edge; use two consecutive vertices of one face (query faces lists them)",
                edge[0], edge[1]
            ),
            CommandError::EmptySelection {
                object,
                needed,
                current,
            } => {
                let n = match needed {
                    Domain::Faces => "faces",
                    Domain::Vertices => "vertices",
                };
                if needed == current {
                    write!(f, "object '{object}' has no {n} selected; run select first or pass {n} ids")
                } else {
                    write!(f, "this command needs {n}, but the selection of '{object}' is in another domain; select {n} or pass {n} ids")
                }
            }
            CommandError::InvalidArgument {
                field,
                reason,
                valid_range,
                hint,
            } => {
                write!(f, "{field}: {reason}")?;
                if let Some(r) = valid_range {
                    if !reason.contains(r.as_str()) {
                        write!(f, " (valid: {r})")?;
                    }
                }
                if let Some(h) = hint {
                    write!(f, "; {h}")?;
                }
                Ok(())
            }
            CommandError::BudgetExceeded {
                op,
                estimated_faces,
                limit,
                limit_kind,
                hint,
                ..
            } => match limit_kind.as_deref() {
                Some("weights") => write!(
                    f,
                    "{op} would solve about {estimated_faces} vertex-joint weights (vertices x deforming joints), over the limit of {limit}; nothing was changed; {hint}"
                ),
                Some("hair_points") => write!(
                    f,
                    "{op} would make about {estimated_faces} strand points in one hair object, over the limit of {limit}; nothing was allocated or changed; {hint}"
                ),
                Some("hair_points_total") => write!(
                    f,
                    "{op} would bring the session to about {estimated_faces} strand points in all hair objects, over the session limit of {limit}; nothing was allocated or changed; {hint}"
                ),
                Some("objects") => write!(
                    f,
                    "{op} would create {estimated_faces} objects, over the limit of {limit} per call; nothing was changed; {hint}"
                ),
                Some("triangulate_work") => write!(
                    f,
                    "{op} would take about {estimated_faces} corner steps, over the limit of {limit} per call; nothing was changed; {hint}"
                ),
                Some("bake") => write!(
                    f,
                    "{op} would take about {estimated_faces} steps, over the limit of {limit} per call; nothing was changed; {hint}"
                ),
                Some("total") => write!(
                    f,
                    "{op} would bring the session to about {estimated_faces} faces in all objects, over the session limit of {limit} (max_total_faces); nothing was allocated or changed; {hint}, or raise the limit with set_limits"
                ),
                _ => write!(
                    f,
                    "{op} would make about {estimated_faces} faces, over the session limit of {limit} (max_faces); nothing was allocated or changed; {hint}, or raise the limit with set_limits"
                ),
            },
            CommandError::NotImplemented { op } => write!(
                f,
                "op '{op}' is defined but not implemented in this build yet; nothing was changed"
            ),
            CommandError::UnsupportedOp { op, feature, hint } => write!(
                f,
                "op '{op}' is not in this build (meshforge was compiled without the '{feature}' feature); nothing was changed; {hint}"
            ),
            CommandError::OpFailed { op, reason } => write!(f, "{op} failed: {reason}"),
            CommandError::CheckFailed {
                op,
                reason,
                failures,
                failures_total,
                ..
            } => {
                write!(f, "{op} failed: {reason}")?;
                let lines: Vec<&str> = failures.iter().take(8).map(|x| x.detail.as_str()).collect();
                if !lines.is_empty() {
                    write!(f, ": {}", lines.join("; "))?;
                }
                let all = failures_total.unwrap_or(failures.len());
                if all > 8 {
                    write!(f, "; and {} more", all - 8)?;
                }
                Ok(())
            }
            CommandError::Import { format, reason } => {
                write!(f, "{format} import failed: {reason}")
            }
            CommandError::Export { reason } => write!(f, "export failed: {reason}"),
            CommandError::UnknownCheckpoint { name, available } => {
                if available.is_empty() {
                    write!(f, "checkpoint '{name}' does not exist; there are no checkpoints (make one with {{\"op\":\"checkpoint\",\"name\":\"{name}\"}})")
                } else {
                    write!(
                        f,
                        "checkpoint '{name}' does not exist; checkpoints: {}",
                        available.join(", ")
                    )
                }
            }
            CommandError::CheckpointLimit {
                name,
                limit_kind,
                would_hold,
                limit,
                checkpoints,
            } => {
                let names: Vec<String> = checkpoints
                    .iter()
                    .take(4)
                    .map(|c| format!("'{}' ({} KB)", c.name, c.bytes / 1024))
                    .collect();
                let what = if limit_kind == "count" {
                    format!("the session would hold {would_hold} checkpoints, over the limit of {limit}")
                } else {
                    format!(
                        "checkpoints would hold about {} KB, over the cap of {} KB",
                        would_hold / 1024,
                        limit / 1024
                    )
                };
                write!(
                    f,
                    "checkpoint '{name}' was not made: {what}; named checkpoints are never dropped automatically, so free room with {{\"op\":\"drop_checkpoint\",\"name\":\"NAME\"}}"
                )?;
                if !names.is_empty() {
                    write!(f, " (largest: {})", names.join(", "))?;
                }
                Ok(())
            }
            CommandError::NothingToUndo => write!(f, "nothing to undo"),
            CommandError::NothingToRedo => write!(f, "nothing to redo"),
            CommandError::Internal { reason } => write!(
                f,
                "internal error (the command was rolled back; please report): {reason}"
            ),
        }
    }
}

impl std::error::Error for CommandError {}

/// Which boolean `boolean` computes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BooleanMode {
    /// Everything in either object.
    Union,
    /// `object` minus `with`.
    Difference,
    /// Everything in both.
    Intersection,
}

/// `generate_texture` projection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectionArg {
    /// A seamless tile repeated over the UVs.
    #[default]
    Tile,
    /// Baked onto the object's UV layout with triplanar projection.
    Triplanar,
}
