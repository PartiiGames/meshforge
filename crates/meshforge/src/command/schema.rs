//! Machine-readable schema of the command API: every op with its fields
//! (type, required, default, range, allowed values), an example, the
//! `select` selector keys and every error code. `meshforge ops --all`
//! prints it; agents learn the API from it.
//!
//! The tables here sit next to the parser ([`Command`]) and the tests below
//! probe the parser with them, so they cannot drift:
//!
//! * every op in [`ALL_OPS`] has exactly one entry, and nothing else does;
//! * each entry's field names equal the fields the deserializer accepts;
//! * `required` matches the deserializer (dropping a required field fails,
//!   a command with only the required fields parses);
//! * each `enum` list equals the variants the deserializer names;
//! * defaults, a value of each declared type, and each example parse;
//! * the selector keys equal the wire keys of [`Selector`];
//! * every [`CommandError`] variant has an entry (an exhaustive `match` in
//!   the `errors!` macro fails to compile otherwise).
//!
//! **Adding an op or a field:** add the variant to [`Command`] and the name
//! to [`ALL_OPS`] as usual, then add (or extend) its [`OpSpec`] in [`OPS`]
//! below. Adding a [`CommandError`] variant: add one line to the `errors!`
//! invocation. `cargo test -p meshforge schema` says what is missing.

use super::types::*;
use crate::ops::creature_ranges as animal;
use serde_json::{json, Map, Value};

/// A numeric range a field must lie in (checked by the op, not the parser).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range {
    /// Smallest allowed value.
    pub min: Option<f64>,
    /// Largest allowed value.
    pub max: Option<f64>,
    /// `min` itself is not allowed (`> min`).
    pub min_exclusive: bool,
}

impl Range {
    fn fmt(x: f64) -> String {
        if x.fract() == 0.0 && x.abs() < 1e15 {
            format!("{}", x as i64)
        } else {
            format!("{x}")
        }
    }

    /// The whole range as text about `name`: `count >= 1`,
    /// `1 <= count <= 10000`, `width > 0`, `0 < profile <= 1`.
    pub fn text(&self, name: &str) -> String {
        let lo = self.min.map(|m| {
            let op = if self.min_exclusive { "<" } else { "<=" };
            (
                Self::fmt(m),
                op,
                if self.min_exclusive { ">" } else { ">=" },
            )
        });
        match (lo, self.max) {
            (Some((m, op, _)), Some(x)) => format!("{m} {op} {name} <= {}", Self::fmt(x)),
            (Some((m, _, rop)), None) => format!("{name} {rop} {m}"),
            (None, Some(x)) => format!("{name} <= {}", Self::fmt(x)),
            (None, None) => String::new(),
        }
    }

    /// The bound `x` breaks, as text about `name` (`count >= 1` for -1),
    /// or the whole range when `x` breaks none (e.g. it is not a whole
    /// number).
    pub fn violated(&self, name: &str, x: f64) -> String {
        if let Some(m) = self.min {
            if x < m || (self.min_exclusive && x <= m) {
                let op = if self.min_exclusive { ">" } else { ">=" };
                return format!("{name} {op} {}", Self::fmt(m));
            }
        }
        if let Some(mx) = self.max {
            if x > mx {
                return format!("{name} <= {}", Self::fmt(mx));
            }
        }
        self.text(name)
    }
}

/// The field `key` of modifier type `ty` (e.g. `array`'s `count`).
pub fn modifier_field(ty: &str, key: &str) -> Option<&'static Field> {
    MODIFIER_TYPES
        .iter()
        .find(|m| m.ty == ty)?
        .fields
        .iter()
        .find(|f| f.name == key)
}

/// What a numeric value `v` of field `f` should be, from the field's own
/// type and range: `int, count >= 1` for a negative count. `None` when the
/// field has no range or `v` is not a number.
pub(crate) fn numeric_expectation(f: &Field, v: &Value) -> Option<String> {
    let r = f.range?;
    let x = v.as_f64()?;
    let kind = if f.ty == "int" && x.fract() != 0.0 {
        "a whole number"
    } else {
        f.ty
    };
    Some(format!("{kind}, {}", r.violated(f.name, x)))
}

/// One field of an op.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Field {
    /// JSON key.
    pub name: &'static str,
    /// Type, from the vocabulary in [`TYPES`].
    pub ty: &'static str,
    /// The command fails to parse without it.
    pub required: bool,
    /// Default as JSON text, when it is a plain value.
    pub default: Option<&'static str>,
    /// Allowed numeric range.
    pub range: Option<Range>,
    /// Allowed string values (empty = any).
    pub enum_values: &'static [&'static str],
    /// What it does, and the default when it is not a plain value.
    pub doc: &'static str,
    /// Keys of a nested object value (type `object`).
    pub children: &'static [Field],
}

impl Field {
    const fn new(name: &'static str, ty: &'static str, required: bool, doc: &'static str) -> Self {
        Field {
            name,
            ty,
            required,
            default: None,
            range: None,
            enum_values: &[],
            doc,
            children: &[],
        }
    }
    const fn req(name: &'static str, ty: &'static str, doc: &'static str) -> Self {
        Self::new(name, ty, true, doc)
    }
    const fn opt(name: &'static str, ty: &'static str, doc: &'static str) -> Self {
        Self::new(name, ty, false, doc)
    }
    const fn def(mut self, json: &'static str) -> Self {
        self.default = Some(json);
        self
    }
    const fn children(mut self, fields: &'static [Field]) -> Self {
        self.children = fields;
        self
    }
    const fn enums(mut self, values: &'static [&'static str]) -> Self {
        self.enum_values = values;
        self
    }
    const fn range(mut self, min: f64, max: f64) -> Self {
        self.range = Some(Range {
            min: Some(min),
            max: Some(max),
            min_exclusive: false,
        });
        self
    }
    const fn at_least(mut self, min: f64) -> Self {
        self.range = Some(Range {
            min: Some(min),
            max: None,
            min_exclusive: false,
        });
        self
    }
    const fn above_up_to(mut self, min: f64, max: f64) -> Self {
        self.range = Some(Range {
            min: Some(min),
            max: Some(max),
            min_exclusive: true,
        });
        self
    }
    const fn positive(mut self) -> Self {
        self.range = Some(Range {
            min: Some(0.0),
            max: None,
            min_exclusive: true,
        });
        self
    }
}

/// One op.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OpSpec {
    /// The `op` tag.
    pub op: &'static str,
    /// One or two sentences.
    pub summary: &'static str,
    /// Every field besides `op`.
    pub fields: &'static [Field],
    /// A complete, valid command (JSON text).
    pub example: &'static str,
}

/// The type vocabulary used in [`Field::ty`].
pub const TYPES: &[(&str, &str)] = &[
    ("string", "JSON string"),
    ("number", "JSON number (finite)"),
    ("int", "non-negative integer"),
    ("bool", "true or false"),
    ("number[2]", "[x, z] array of 2 numbers"),
    ("number[3]", "[x, y, z] array of 3 numbers"),
    ("number[4]", "[x, y, z, w] array of 4 numbers"),
    ("int[]", "array of non-negative integer ids"),
    ("number[]", "array of numbers"),
    ("int[2]", "array of 2 non-negative integer ids"),
    ("int[3]", "array of 3 non-negative integers, e.g. [i, j, k]"),
    ("string[]", "array of strings"),
    ("string | string[]", "a string, or an array of strings"),
    ("int[2][]", "array of edges, each [a, b] vertex ids"),
    ("int[][2]", "two arrays of non-negative integer ids"),
    ("number[2][]", "array of [x, y] points"),
    ("number[3][]", "array of [x, y, z] points"),
    (
        "surface_point[]",
        "array of points on mesh faces {face: int, weights: [number, ...] one per face corner, summing to 1}",
    ),
    ("number | number[2]", "a number, or a [start, end] array of 2 numbers"),
    (
        "section[]",
        "array of loft sections {points?: [[x,z],...], y?: number, offset?: [x,y,z], scale?: number | [sx,sz], rotate_deg?: number | [rx,ry,rz]}",
    ),
    (
        "joint[]",
        "array of skeleton joints {name: string, parent?: string, head: [x,y,z], tail?: [x,y,z]}, parents first",
    ),
    (
        "collider_motion[]",
        "array of moving colliders {object: string, keys: motion_key[], pivot?: [x,y,z]}",
    ),
    (
        "cloth_region[]",
        "array of cloth regions {select: selector, bend_scale?: number, stretch_scale?: number}",
    ),
    (
        "lattice_point[]",
        "array of moved lattice points {index: [i, j, k], offset: [x, y, z] | position: [x, y, z]}",
    ),
    (
        "spline[]",
        "array of splines {points: [[x,y,z], ...], type?: bezier | poly | nurbs, cyclic?: bool, handles?: auto | vector | aligned | free (or one per point), handles_right?, left?: [[x,y,z], ...], right?, tilt_deg?: number[], radius?: number[], weights?: number[], order?: int, endpoint?: bool, resolution?: int}",
    ),
    (
        "curve_point[]",
        "array of point changes {index: int, position?: [x,y,z], offset?: [x,y,z], left?: [x,y,z], right?: [x,y,z], handles?: string, handles_right?: string, tilt_deg?: number, radius?: number, weight?: number}",
    ),
    (
        "cloth_target_region[]",
        "array of target regions {select: selector, weight: number}",
    ),
    (
        "motion_key[]",
        "array of keyframes {frame: int, rotations?: joint rotations (degrees), rotate?: [rx,ry,rz] degrees, translate?: [x,y,z]}, frames increasing",
    ),
    (
        "light[]",
        "array of lights: {\"type\":\"sun\", direction: [x,y,z], strength?: W/m², color?: [r,g,b]} or {\"type\":\"point\", position: [x,y,z], power?: W, color?: [r,g,b]}",
    ),
    (
        "joint rotations",
        "object of joint name -> [rx, ry, rz] Euler angles, e.g. {\"knee\": [60, 0, 0]}",
    ),
    (
        "joint transforms",
        "object of joint name -> {translation?: [x,y,z], rotation?: [x,y,z,w] quaternion, euler?: [rx,ry,rz] degrees, scale?: [x,y,z]}, e.g. {\"knee\": {\"euler\": [60, 0, 0]}}",
    ),
    (
        "name weights",
        "object of name -> number, e.g. {\"smile\": 0.5}",
    ),
    (
        "modifier",
        "a modifier object {\"type\":..., params..., \"enabled\"?}; see \"modifier\"",
    ),
    ("modifier[]", "array of modifier objects (a whole stack)"),
    (
        "constraint",
        "a rig constraint's settings {\"type\":..., target?, influence?, ...}; see \"constraint\"",
    ),
    (
        "constraint keys",
        "some of a constraint's settings, e.g. {\"influence\":0.5}",
    ),
    (
        "joint limits",
        "object of joint name -> {x?: [min, max], y?: [min, max], z?: [min, max]} degrees; an axis left out is free, [0, 0] locks it, e.g. {\"knee\": {\"x\": [0, 150], \"y\": [0, 0], \"z\": [0, 0]}}",
    ),
    (
        "modifier keys",
        "some keys of a modifier object (its type's fields and \"enabled\"), e.g. {\"count\":5}",
    ),
    (
        "sewing_pattern",
        "a sewing pattern {panels: [{name, edges: [{name, points: [[x, y], ...]}]}], seams: [{a: [panel, edge], b: [panel, edge]}], front?: [panel], band?: [[panel, edge]]}: each outline closed and counter-clockwise seen from outside, each edge starting where the last ended (metres); a seam joins a's start to b's end; band (default: every unsewn edge) names the band's edges, one loop or one chain, and leaves the other unsewn edges free (an opening)",
    ),
    (
        "band_shape",
        "a band's shape seen from above: {oval: [half_x, half_z]} (metres: sideways, front to back) or {curve: [[x, z], ...]} (a closed curve round the Y axis, 8..=10000 points, every ray from the axis crossing it once); scaled to the pattern's band length",
    ),
    (
        "recipe",
        "a procedural texture recipe object {fields, base_color, roughness, metallic, height, normal, ao, wear, size, seed, tileable}; see generate_texture",
    ),
    (
        "number | number[3]",
        "a number (uniform) or an [x, y, z] array",
    ),
    (
        "string | number[3]",
        "one of the enum names, or an [x, y, z] point",
    ),
    (
        "number[3|4]",
        "array of 3 or 4 numbers ([r,g,b] or [r,g,b,a])",
    ),
    (
        "number[3|4][]",
        "array of colours, each [r,g,b] or [r,g,b,a]",
    ),
    (
        "object",
        "JSON object; its keys are listed under \"fields\"",
    ),
    (
        "base64",
        "base64 string (a data:...;base64, prefix is accepted)",
    ),
    (
        "selector",
        "an object with exactly one selector key; see \"selector\"",
    ),
    (
        "edge_selector",
        "an object naming edges by rule (one of sharper_than_deg, all, edges); see \"edge_selector\"",
    ),
];

/// The keys of one loft section (the `section[]` type), in the order the
/// GBNF grammar writes them.
pub const LOFT_SECTION_FIELDS: &[Field] = &[
    Field::opt(
        "points",
        "number[2][]",
        "Closed [x, z] outline; default: the previous section's (the first must give it).",
    ),
    Field::opt("y", "number", "Height; default: the section's index."),
    Field::opt(
        "offset",
        "number[3]",
        "Translation [x, y, z] added after y.",
    ),
    Field::opt(
        "scale",
        "number | number[2]",
        "A number or [sx, sz] (default 1, != 0).",
    ),
    Field::opt(
        "rotate_deg",
        "number | number[3]",
        "A twist around Y in degrees, or [rx, ry, rz] Euler degrees.",
    ),
];

/// Fields of one `bake_lightmap` light (`"light[]"`): `type` sun takes
/// direction / strength / color, point takes position / power / color.
pub const LIGHT_FIELDS: &[Field] = &[
    Field::req("type", "string", "sun or point.").enums(&["sun", "point"]),
    Field::opt("direction", "number[3]", "sun: the direction the light travels."),
    Field::opt("strength", "number", "sun: irradiance in W/m² facing it (default 1)."),
    Field::opt("position", "number[3]", "point: position."),
    Field::opt("power", "number", "point: power in watts (default 100)."),
    Field::opt("color", "number[3]", "Linear RGB colour (default white)."),
];

/// The keys of one moving collider of `cloth_simulate` (the
/// `collider_motion[]` type).
pub const COLLIDER_MOTION_FIELDS: &[Field] = &[
    Field::req("object", "string", "The collider (listed in colliders)."),
    Field::req("keys", "motion_key[]", "Keyframes with increasing frames; held before the first and after the last."),
    Field::opt("pivot", "number[3]", "Centre of the keys' rotate (default the origin)."),
];

/// The keys of one stiffness region of `cloth_simulate` (the
/// `cloth_region[]` type).
pub const CLOTH_REGION_FIELDS: &[Field] = &[
    Field::req("select", "selector", "The region's vertices (faces pick their vertices), e.g. {\"tag\":\"front\"}."),
    Field::opt("bend_scale", "number", "Multiplier of bend on the region.").def("1").range(0.0, 1e6),
    Field::opt("stretch_scale", "number", "Multiplier of stretch and shear on the region.").def("1").range(0.0, 1e6),
    Field::opt("shape_stiffness", "number", "Shape-matching stiffness on the region (1/s²; 0 = none), replacing the cloth's shape_stiffness there.").range(0.0, 1e9),
];

/// The keys of one moved point of the `lattice` modifier (the
/// `lattice_point[]` type; the GBNF `lattice-point` rule lists them in
/// this order).
pub const LATTICE_POINT_FIELDS: &[Field] = &[
    Field::req("index", "int[3]", "[i, j, k]: the point, each index below the resolution on its axis."),
    Field::opt("offset", "number[3]", "Move it by this much from its rest position. Give offset or position."),
    Field::opt("position", "number[3]", "Move it to this point (mesh space). Give offset or position."),
];

const HANDLE_TYPES: &[&str] = &["auto", "vector", "aligned", "free"];

/// The keys of one spline of a curve object (the `spline[]` type).
pub const SPLINE_FIELDS: &[Field] = &[
    Field::req("points", "number[3][]", "The points [x, y, z] (nurbs: control points)."),
    Field::opt("type", "string", "bezier (smooth through the points), poly (straight) or nurbs (pulled towards the points).").def("\"bezier\"").enums(&["bezier", "poly", "nurbs"]),
    Field::opt("cyclic", "bool", "The end joins the start.").def("false"),
    Field::opt("handles", "string | string[]", "bezier: one handle type for every point, or one per point: auto (smooth), vector (straight to the neighbour: a sharp corner), aligned or free (both read left / right). Default auto; free when left or right is given.").enums(HANDLE_TYPES),
    Field::opt("handles_right", "string | string[]", "bezier: the right side's types where they differ from handles.").enums(HANDLE_TYPES),
    Field::opt("left", "number[3][]", "bezier: handle position towards the previous point, one per point (default: mirrors right)."),
    Field::opt("right", "number[3][]", "bezier: handle position towards the next point, one per point (default: mirrors left)."),
    Field::opt("tilt_deg", "number[]", "Turn about the curve in degrees, one per point (default 0)."),
    Field::opt("radius", "number[]", "Size factor, one per point (default 1; 0 closes to a tip)."),
    Field::opt("weights", "number[]", "nurbs: pull of each point (default 1)."),
    Field::opt("order", "int", "nurbs: degree + 1.").def("4").range(2.0, 6.0),
    Field::opt("endpoint", "bool", "nurbs, open: start and end at the end points.").def("true"),
    Field::opt("resolution", "int", "Segments per span (default: the curve's).").range(1.0, 1024.0),
];

/// The keys of one point change of `curve_edit` (the `curve_point[]` type).
pub const CURVE_POINT_FIELDS: &[Field] = &[
    Field::req("index", "int", "The point, from 0."),
    Field::opt("position", "number[3]", "Move it here (its handles move along). Give position or offset."),
    Field::opt("offset", "number[3]", "Move it by this much."),
    Field::opt("left", "number[3]", "Left handle position (an automatic handle becomes free)."),
    Field::opt("right", "number[3]", "Right handle position."),
    Field::opt("handles", "string", "Handle type of both sides.").enums(HANDLE_TYPES),
    Field::opt("handles_right", "string", "Handle type of the right side where it differs.").enums(HANDLE_TYPES),
    Field::opt("tilt_deg", "number", "Tilt in degrees."),
    Field::opt("radius", "number", "Size factor.").range(0.0, 1e6),
    Field::opt("weight", "number", "nurbs weight."),
];

/// The keys of one target region of `cloth_simulate` (the
/// `cloth_target_region[]` type).
pub const CLOTH_TARGET_REGION_FIELDS: &[Field] = &[
    Field::req("select", "selector", "The region's vertices (faces pick their vertices), e.g. {\"tag\":\"crown\"}."),
    Field::req("weight", "number", "Multiplier of target_strength on the region (0: not pulled).").range(0.0, 1e3),
];

/// The keys of one keyframe of a moving collider (the `motion_key[]`
/// type); between keys every number is interpolated linearly.
pub const MOTION_KEY_FIELDS: &[Field] = &[
    Field::req("frame", "int", "Frame of the simulation (0 = its start)."),
    Field::opt("rotations", "joint rotations", "Skeleton pose of a skinned collider: joint -> [rx, ry, rz] degrees, as in pose; joints not named are in bind pose at this key."),
    Field::opt("rotate", "number[3]", "Rigid turn after the pose: Euler degrees about X, then Y, then Z, around pivot."),
    Field::opt("translate", "number[3]", "Rigid move after the turn."),
];

/// The keys of a transform key (`keyframe`'s `transform` and each entry
/// of `joints`): parts left out are not keyed.
pub const TRS_FIELDS: &[Field] = &[
    Field::opt("translation", "number[3]", "[x, y, z]."),
    Field::opt("rotation", "number[]", "Quaternion [x, y, z, w] (normalised)."),
    Field::opt("euler", "number[3]", "Instead of rotation: degrees about X, then Y, then Z."),
    Field::opt("scale", "number[3]", "[x, y, z]."),
];

/// The keys of one surface point (the `surface_point[]` type).
pub const SURFACE_POINT_FIELDS: &[Field] = &[
    Field::req("face", "int", "Face id."),
    Field::req("weights", "number[]", "One weight per face corner, in the face's corner order, summing to 1 (3 for a triangle, 4 for a quad)."),
];

/// The keys of one skeleton joint (the `joint[]` type), in the order the
/// GBNF grammar writes them.
pub const JOINT_FIELDS: &[Field] = &[
    Field::req("name", "string", "Unique joint name."),
    Field::opt(
        "parent",
        "string",
        "Parent joint name (listed earlier); omit for a root.",
    ),
    Field::req("head", "number[3]", "Joint position [x, y, z]."),
    Field::opt(
        "tail",
        "number[3]",
        "Where the bone ends; used for a joint without children (a <name>_end tip joint is added there).",
    ),
];

/// Keys every command accepts besides its own fields (taken off before the
/// command is parsed).
pub const COMMON_FIELDS: &[Field] = &[Field::opt(
    "reply",
    "string",
    "Result form: full (default, or the session's set_limits default_reply), or brief: one short line {\"op\",\"object\",\"ok\",\"new\",\"deleted\",\"warnings\"} plus the command's own payload (query, uv, limits, export), and the reply ends with \"objects\": [{\"name\",\"tris\",\"shells\",\"boundary_loops\",\"bbox\":[min,max]}] for every object touched; in a batch, lines that only echo the request are dropped and \"applied\" counts the commands that ran. Errors are always full.",
)
.enums(&["full", "brief"])];

const FILE_OBJECTS: Field = Field::opt(
    "objects",
    "string[]",
    "Object names. Default: all objects. Hidden objects (set_visibility) are left out.",
);
const FILE_MODIFIERS: Field = Field::opt(
    "apply_modifiers",
    "bool",
    "Export the meshes with their modifier stacks evaluated (false: the cage meshes).",
)
.def("true");
const FILE_NORMALS: Field = Field::opt("normals", "string", "Normals written, as in export_glb.")
    .def("\"object\"")
    .enums(&["object", "auto", "flat", "smooth", "keep"]);
const FILE_ANGLE: Field = Field::opt(
    "angle_deg",
    "number",
    "auto (and object, for objects without shading): the hard-edge angle.",
)
.def("30")
.range(0.0, 180.0);
const FILE_Z_UP: Field =
    Field::opt("z_up", "bool", "Write Z-up: (x, y, z) -> (x, -z, y).").def("false");
const FILE_PATH: Field = Field::opt(
    "path",
    "string",
    "Where to write the file. The core echoes it; the meshforge CLI writes the file there (and drops the base64).",
);
const FILE_HIDDEN: Field = Field::opt(
    "include_hidden",
    "bool",
    "Also export hidden objects (set_visibility).",
)
.def("false");
const OBJECT: Field = Field::req("object", "string", "Object name.");
const SHADE_TARGET: Field = Field::opt(
    "target",
    "string",
    "Without faces: object (every face) or selection (the selected faces).",
)
.def("\"object\"")
.enums(&["selection", "object"]);
const FACES_SEL: Field = Field::opt(
    "faces",
    "int[]",
    "Face ids (non-empty). Default: the object's current face selection.",
);
const STEPS: Field = Field::opt("steps", "int", "How many steps.")
    .def("1")
    .at_least(1.0);

const HAIR_BAKE_FIELDS: &[Field] = &[
    Field::opt("size", "int[2]", "Atlas size in pixels [width, height], each 16..=4096, at most 8 Mi pixels.").def("[1024, 512]"),
    Field::opt("color_variation", "number", "Per-strand brightness variation (0.15: +-15 %).").def("0.15").range(0.0, 1.0),
    Field::opt("seed", "int", "Seed of the per-strand variation and ids.").def("0"),
    Field::opt("alpha_cutoff", "number", "Alpha below this is cut out (the material's alpha_cutoff; union alpha only).").def("0.3").range(0.0, 1.0),
    Field::opt("alpha", "string", "union: the cell's cards' strands together, material mask at alpha_cutoff (keeps the silhouette, overstates opacity); coverage: one card's mean coverage, material blend.").def("\"union\"").enums(&["union", "coverage"]),
];

const PROPORTIONAL_FIELDS: &[Field] = &[
    Field::opt("radius", "number", "Distance from the moved vertices at which the influence reaches 0 (> 0).").def("1"),
    Field::opt("falloff", "string", "Shape of the influence.")
        .def("\"smooth\"")
        .enums(&[
            "smooth",
            "sphere",
            "root",
            "inverse_square",
            "sharp",
            "linear",
            "constant",
        ]),
    Field::opt(
        "connected",
        "bool",
        "Measure along the surface; parts that are not joined to the moved vertices stay.",
    )
    .def("false"),
];

const HAIR_FUR_TEXTURE_FIELDS: &[Field] = &[
    Field::opt("size", "int", "Shell texture side in pixels (the fin texture is size x size/2).").def("256").range(16.0, 2048.0),
    Field::opt("density", "number", "Fraction of shell texels holding a hair.").def("0.5").range(0.0, 1.0),
    Field::opt("length_random", "number", "Random shortening of hairs (0: all full length).").def("0.3").range(0.0, 1.0),
    Field::opt("color", "number[3]", "Linear RGB, each 0..=1.").def("[0.35, 0.25, 0.15]").range(0.0, 1.0),
    Field::opt("seed", "int", "Seed of the hair placement and variation.").def("0"),
];

const TEXTURE_SLOT_FIELDS: &[Field] = &[
    Field::opt("image", "string", "Image name from load_image or an import (required)."),
    Field::opt("uv", "int", "UV set: 0 = uv0.").def("0").range(0.0, 7.0),
    Field::opt("offset", "number[2]", "UV offset, applied last (KHR_texture_transform)."),
    Field::opt("scale", "number[2]", "UV scale, applied first: [4,4] tiles the image 4 times."),
    Field::opt("rotation_deg", "number", "UV rotation, degrees counter-clockwise, applied after scale.").range(-360.0, 360.0),
    Field::opt("rotation", "number", "UV rotation in radians (glTF's unit) instead of rotation_deg; imported textures report this, exactly as in the file.").range(-7.0, 7.0),
    Field::opt("transform_uv", "int", "UV set the transform reads instead of uv (rarely needed).").range(0.0, 7.0),
    Field::opt("wrap_u", "string", "Wrap along U.").def("\"repeat\"").enums(&["repeat", "clamp", "mirror"]),
    Field::opt("wrap_v", "string", "Wrap along V.").def("\"repeat\"").enums(&["repeat", "clamp", "mirror"]),
    Field::opt("filter", "string", "Magnification filter (default: the viewer's choice); nearest for pixel art.").enums(&["nearest", "linear"]),
    Field::opt("min_filter", "string", "Minification filter (default: the viewer's choice).").enums(&["nearest", "linear", "nearest_mipmap_nearest", "linear_mipmap_nearest", "nearest_mipmap_linear", "linear_mipmap_linear"]),
    Field::opt("strength", "number", "normal_texture: bump scale (-100..=100); occlusion_texture: strength (0..=1). Not allowed on other maps.").def("1"),
];

const TEXTURE_MASK_FIELDS: &[Field] = &[
    Field::opt("image", "string", "PNG image name from load_image, painted in the surface's UV layout (required)."),
    Field::opt("channel", "string", "Value read: a colour channel or the luma.").def("\"luma\"").enums(&["r", "g", "b", "a", "luma"]),
    Field::opt("uv", "int", "UV set of the surface: 0 = uv0.").def("0").range(0.0, 7.0),
    Field::opt("invert", "bool", "Use 1 - value.").def("false"),
];

const FLOW_TEXTURE_FIELDS: &[Field] = &[
    Field::opt("image", "string", "PNG flow map name from load_image, painted in the surface's UV layout (required)."),
    Field::opt("uv", "int", "UV set of the surface: 0 = uv0.").def("0").range(0.0, 7.0),
];

/// The `select` field of the weight-editing ops.
const SELECT_FIELD: Field = Field::opt(
    "select",
    "selector",
    "Only these vertices (faces pick their vertices), e.g. {\"tag\":\"top\"}; default: every vertex (the current selection is not used).",
);

/// Every op, in [`ALL_OPS`] order.
pub const OPS: &[OpSpec] = &[
    OpSpec {
        op: "create_primitive",
        summary: "Adds an object made from a primitive shape. Y is up; passing a parameter the kind does not take is an error.",
        fields: &[
            Field::req("kind", "string", "Shape: cube (size), grid (nx, ny, size_x, size_y; lies in XY facing +Z), uv_sphere (radius, segments, rings), cylinder along Y (radius, height, segments, capped), cone along Y, apex up (radius, height, segments, capped), torus around Y (radius, minor_radius, segments, rings), capsule along Y (radius, height tip to tip, segments, rings), ico_sphere (radius, subdivisions), circle in XZ facing +Y (radius, segments, fill). Face counts: cube 6, grid nx*ny, uv_sphere segments*rings, cylinder segments+2, cone segments+1, torus segments*rings, capsule segments*(2*rings+1), ico_sphere 20*4^(subdivisions-1), circle 1 (triangle_fan: segments).")
                .enums(&["cube", "grid", "uv_sphere", "cylinder", "cone", "torus", "capsule", "ico_sphere", "circle"]),
            Field::opt("name", "string", "Object name (must be new). Default: the kind, made unique (cube, cube.1, ...)."),
            Field::opt("size", "number | number[3]", "cube: edge length, or [x, y, z] for a box.").def("1").positive(),
            Field::opt("radius", "number", "uv_sphere, ico_sphere, circle, cylinder, cone: radius (default 0.5); torus: ring radius to the tube centre (default 0.5); capsule: radius (default 0.25).").positive(),
            Field::opt("minor_radius", "number", "torus: tube radius, below radius.").def("0.15").positive(),
            Field::opt("height", "number", "cylinder, cone: height along Y; capsule: tip to tip, at least 2*radius.").def("1").positive(),
            Field::opt("segments", "int", "uv_sphere, cylinder, cone, capsule: segments around Y (default 16); torus: around Y (default 24); circle: vertices (default 32).").range(3.0, 4096.0),
            Field::opt("rings", "int", "uv_sphere: rings pole to pole (default 8, min 2); torus: around the tube (default 12, min 3); capsule: per rounded end (default 4, min 1).").range(1.0, 4096.0),
            Field::opt("capped", "bool", "cylinder, cone: close the ends.").def("true"),
            Field::opt("nx", "int", "grid: quads along X.").def("1").range(1.0, 2048.0),
            Field::opt("ny", "int", "grid: quads along Y.").def("1").range(1.0, 2048.0),
            Field::opt("size_x", "number", "grid: extent along X.").def("1").positive(),
            Field::opt("size_y", "number", "grid: extent along Y.").def("1").positive(),
            Field::opt("center", "number[3]", "Moves the new object here.").def("[0,0,0]"),
            Field::opt("subdivisions", "int", "ico_sphere: 1 is the icosahedron; each step splits every triangle in four.").def("2").range(1.0, 10.0),
            Field::opt("fill", "string", "circle: one polygon, or a centre vertex and a triangle fan.").def("\"ngon\"").enums(&["ngon", "triangle_fan"]),
        ],
        example: r#"{"op":"create_primitive","kind":"cube","name":"box","size":2}"#,
    },
    OpSpec {
        op: "delete_object",
        summary: "Removes an object and its transform and shape-key keys from the session (undoable).",
        fields: &[OBJECT],
        example: r#"{"op":"delete_object","object":"box"}"#,
    },
    OpSpec {
        op: "rename_object",
        summary: "Renames an object (undoable); its geometry, selection, modifiers, materials, tags and skin stay. The reply lists the new name in created_objects and the old one in deleted_objects.",
        fields: &[
            Field::req("object", "string", "The object's current name."),
            Field::req("name", "string", "The new name: not empty, not taken by another object (object_exists). The same name is a no-op with a warning."),
        ],
        example: r#"{"op":"rename_object","object":"box","name":"crate"}"#,
    },
    OpSpec {
        op: "set_visibility",
        summary: "Hides an object from the exports, or shows it again (undoable; like Blender's render visibility). A hidden object is still a boolean operand, its modifiers still evaluate, and query lists it with hidden true.",
        fields: &[
            OBJECT,
            Field::req("hidden", "bool", "true hides the object from export; false shows it again."),
        ],
        example: r#"{"op":"set_visibility","object":"cutter","hidden":true}"#,
    },
    OpSpec {
        op: "extrude",
        summary: "Region-extrudes faces along their normals by distance (negative = inwards) and selects the extruded caps.",
        fields: &[
            OBJECT,
            FACES_SEL,
            Field::req("distance", "number", "Distance along the normals; negative extrudes inwards."),
        ],
        example: r#"{"op":"extrude","object":"box","faces":[3],"distance":0.2}"#,
    },
    OpSpec {
        op: "subdivide",
        summary: "Catmull-Clark subdivision of the whole object; each level multiplies the face count by about 4.",
        fields: &[
            OBJECT,
            Field::opt("levels", "int", "Subdivision levels.").def("1").range(1.0, 4.0),
        ],
        example: r#"{"op":"subdivide","object":"box","levels":2}"#,
    },
    OpSpec {
        op: "mirror",
        summary: "Mirrors the object across the plane through the origin normal to axis and joins the halves, welding vertices on the plane.",
        fields: &[
            OBJECT,
            Field::req("axis", "string", "Mirror axis (the plane is normal to it).").enums(&["x", "y", "z"]),
            Field::opt("merge_distance", "number", "Weld vertices on the mirror plane within this distance.").def("0.0001").at_least(0.0),
        ],
        example: r#"{"op":"mirror","object":"box","axis":"x","merge_distance":0.001}"#,
    },
    OpSpec {
        op: "merge_by_distance",
        summary: "Welds vertices closer than distance: the given vertices, else the selection's vertices, else all.",
        fields: &[
            OBJECT,
            Field::req("distance", "number", "Weld distance.").positive(),
            Field::opt("vertices", "int[]", "Restrict to these vertex ids. Default: the current selection's vertices, or all vertices when nothing is selected."),
        ],
        example: r#"{"op":"merge_by_distance","object":"box","distance":0.0001}"#,
    },
    OpSpec {
        op: "loop_cut",
        summary: "Inserts edge loops across the ring of quads through an edge: name it by two vertex ids consecutive in a face (query faces lists them), or give select (edges by rule; every ring they lie on is cut once).",
        fields: &[
            OBJECT,
            Field::opt("edge", "int[2]", "The edge as its two vertex ids. Give edge or select."),
            Field::opt("select", "edge_selector", "Edges by rule, e.g. {\"edges\":\"vertical\"} (cuts across every ring of vertical edges: horizontal loops) or {\"edges\":\"between\",\"a\":{\"tag\":\"top\"},\"b\":{\"tag\":\"front\"}}; see \"edge_selector\"."),
            Field::opt("cuts", "int", "Number of loops.").def("1").range(1.0, 64.0),
        ],
        example: r#"{"op":"loop_cut","object":"box","edge":[0,2],"cuts":2}"#,
    },
    OpSpec {
        op: "delete_faces",
        summary: "Deletes faces; edges left without faces go too, and vertices left without edges unless keep_isolated_vertices.",
        fields: &[
            OBJECT,
            FACES_SEL,
            Field::opt("keep_isolated_vertices", "bool", "Keep vertices that end up without edges.").def("false"),
        ],
        example: r#"{"op":"delete_faces","object":"box","faces":[3]}"#,
    },
    OpSpec {
        op: "decimate",
        summary: "Simplifies the object by edge collapse (quadric error with UV/normal/seam/boundary terms and skin weights kept); the output is triangles. Give exactly one of ratio, triangles or error. Renumbers ids.",
        fields: &[
            OBJECT,
            Field::opt("ratio", "number", "Keep this fraction of the triangles.").above_up_to(0.0, 1.0),
            Field::opt("triangles", "int", "Keep at most this many triangles."),
            Field::opt("error", "number", "Collapse while the error stays below this, relative to the bounding-box diagonal.").at_least(0.0),
            Field::opt("lock_vertices", "int[]", "Vertices that must not move (their faces are kept)."),
            Field::opt("lock_selection", "bool", "Also lock the vertices of the current selection.").def("false"),
            Field::opt("feature_angle", "number", "Keep edges sharper than this many degrees like seams (default: none).").range(0.0, 180.0),
            Field::opt("lock_boundary", "bool", "Never move boundary vertices.").def("false"),
            Field::opt("keep_shells", "bool", "Never remove a small shell entirely.").def("false"),
            Field::opt("preserve_seams", "bool", "Keep UV seams in place; false lets them move like any edge (lower shape error, UVs near seams may stretch).").def("true"),
        ],
        example: r#"{"op":"decimate","object":"rock","ratio":0.5}"#,
    },
    OpSpec {
        op: "transform",
        summary: "Scales, then rotates (Euler degrees, X then Y then Z), then translates vertices about a pivot. Give at least one of translate, rotate_deg, scale.",
        fields: &[
            OBJECT,
            Field::opt("target", "string", "What moves when neither faces nor vertices is given: the selection or the whole object. Omitted with nothing selected: the whole object, with a warning; \"selection\" with nothing selected is an error.")
                .def("\"selection\"")
                .enums(&["selection", "object"]),
            Field::opt("faces", "int[]", "Move the vertices of these faces (not with vertices)."),
            Field::opt("vertices", "int[]", "Move these vertices (not with faces)."),
            Field::opt("translate", "number[3]", "Translation."),
            Field::opt("rotate_deg", "number[3]", "Euler rotation in degrees, applied X, then Y, then Z."),
            Field::opt("scale", "number | number[3]", "Uniform (2) or per-axis ([1,2,1]) scale."),
            Field::opt("pivot", "string | number[3]", "Pivot for scale and rotation: mean of the moved vertices (centroid), their bounding-box centre, the world origin, or a point.")
                .def("\"centroid\"")
                .enums(&["centroid", "bbox_center", "origin"]),
            Field::opt("proportional", "object", "Proportional editing: the vertices around come along, less the further away they are: a vertex of weight 0.5 gets half the translation, scale and angles (270 degrees turn it by 135, 360 by 180).").children(PROPORTIONAL_FIELDS),
        ],
        example: r#"{"op":"transform","object":"box","target":"object","rotate_deg":[0,45,0],"scale":[1,2,1]}"#,
    },
    OpSpec {
        op: "bevel",
        summary: "Rounds or chamfers edges (or cuts off vertices) into strips of segments faces with corner patches. Name the target with exactly one of edges, faces (their region's border), vertices or select; default: the current selection. Selects the new faces.",
        fields: &[
            OBJECT,
            Field::opt("edges", "int[2][]", "Edges, each as two vertex ids."),
            Field::opt("faces", "int[]", "Bevel the border edges of this face region."),
            Field::opt("vertices", "int[]", "With affect vertices: cut these off; otherwise bevel the edges between two of them."),
            Field::opt("select", "edge_selector", "Edges by rule, e.g. {\"edges\":\"border\",\"of\":{\"tag\":\"top\"}} (the top rim) or {\"sharper_than_deg\":30}; see \"edge_selector\"."),
            Field::opt("affect", "string", "Bevel edges, or cut off vertices.")
                .def("\"edges\"")
                .enums(&["edges", "vertices"]),
            Field::req("width", "number", "Bevel size, measured per width_mode (0 = no-op with a warning).").range(0.0, 1e6),
            Field::opt("width_mode", "string", "offset (from the old edge along each face), width (across the strip), depth (from the old edge to the strip) or percent (of the neighbouring edge lengths).")
                .def("\"offset\"")
                .enums(&["offset", "width", "depth", "percent"]),
            Field::opt("segments", "int", "Profile segments (1 = flat chamfer).").def("1").range(1.0, 256.0),
            Field::opt("profile", "number", "Profile shape: 0.5 circular, 0.25 straight, towards 1 boxy.").def("0.5").above_up_to(0.0, 1.0),
            Field::opt("clamp", "bool", "Shrink the width where bevels would overlap (with a warning).").def("true"),
            Field::opt("harden_normals", "bool", "Store normals that keep the big faces flat-shaded.").def("false"),
        ],
        example: r#"{"op":"bevel","object":"chest","select":{"sharper_than_deg":30},"width":0.05,"segments":3}"#,
    },
    OpSpec {
        op: "array",
        summary: "Repeats the whole object count times (including the original): linear (offset between copies) or radial (axis, angle_deg, center, rotate_copies); count2/offset2 and count3/offset3 repeat the row into a 2D/3D grid. The original keeps its ids; the copies' faces are selected.",
        fields: &[
            OBJECT,
            Field::req("count", "int", "Copies including the original.").range(1.0, 10000.0),
            Field::opt("offset", "number[3]", "Linear: translation between copies.").def("[1,0,0]"),
            Field::opt("axis", "string | number[3]", "Radial: rotation axis, a name or a direction (makes the array radial).").enums(&["x", "y", "z"]),
            Field::opt("angle_deg", "number", "Radial: total angle; a full turn spaces copies 360/count apart, a partial one puts the last copy at the angle.").def("360"),
            Field::opt("center", "number[3]", "Radial: a point on the axis.").def("[0,0,0]"),
            Field::opt("merge_distance", "number", "Weld coincident vertices where copies touch (0 = off).").def("0").at_least(0.0),
            Field::opt("rotate_copies", "bool", "Radial: turn each copy with its position; false keeps copies upright and only moves them around the axis (stool legs).").def("true"),
            Field::opt("count2", "int", "Grid: repeat the whole row this many times along offset2 (count*count2*count3 <= 10000).").range(1.0, 10000.0),
            Field::opt("offset2", "number[3]", "Grid: translation between rows (required with count2)."),
            Field::opt("count3", "int", "Grid: repeat all rows this many times along offset3.").range(1.0, 10000.0),
            Field::opt("offset3", "number[3]", "Grid: translation between layers (required with count3)."),
        ],
        example: r#"{"op":"array","object":"chest","count":3,"offset":[1.5,0,0]}"#,
    },
    OpSpec {
        op: "solidify",
        summary: "Gives a surface thickness: a reversed inner shell plus rim quads along open boundaries. Selects the inner shell.",
        fields: &[
            OBJECT,
            Field::req("thickness", "number", "Wall thickness.").positive(),
            Field::opt("offset", "number", "Wall placement: -1 grows inwards, 1 outwards, 0 centred.").def("-1").range(-1.0, 1.0),
            Field::opt("even_thickness", "bool", "Keep the wall thickness at corners.").def("false"),
            Field::opt("fill_rim", "bool", "Close open boundaries with rim quads.").def("true"),
        ],
        example: r#"{"op":"solidify","object":"sheet","thickness":0.05}"#,
    },
    OpSpec {
        op: "add_modifier",
        summary: "Adds a modifier to the object's non-destructive stack (evaluated on top of the mesh for preview and export; edits keep acting on the cage). Returns modifiers {stack, stages, evaluated}.",
        fields: &[
            OBJECT,
            Field::req("modifier", "modifier", "The modifier, e.g. {\"type\":\"bevel\",\"width\":0.02,\"segments\":3,\"angle_deg\":30}."),
            Field::opt("index", "int", "Position in the stack. Default: the end."),
        ],
        example: r#"{"op":"add_modifier","object":"rounded","modifier":{"type":"bevel","width":0.05,"segments":3,"angle_deg":30}}"#,
    },
    OpSpec {
        op: "set_modifier",
        summary: "Changes the modifier at index: only some keys (set, merged into the existing modifier and validated), a whole new definition (modifier), and/or switches it on or off.",
        fields: &[
            OBJECT,
            Field::req("index", "int", "Stack position."),
            Field::opt("set", "modifier keys", "The keys to change, e.g. {\"count\":5}; the rest stay. The type cannot change. Not with modifier."),
            Field::opt("modifier", "modifier", "Whole new definition. Default: keep. Not with set."),
            Field::opt("enabled", "bool", "Enable or disable. Default: keep."),
        ],
        example: r#"{"op":"set_modifier","object":"fence","index":0,"set":{"count":5}}"#,
    },
    OpSpec {
        op: "remove_modifier",
        summary: "Removes the modifier at index from the stack.",
        fields: &[OBJECT, Field::req("index", "int", "Stack position.")],
        example: r#"{"op":"remove_modifier","object":"rounded","index":2}"#,
    },
    OpSpec {
        op: "move_modifier",
        summary: "Moves the modifier at from to position to.",
        fields: &[
            OBJECT,
            Field::req("from", "int", "Current position."),
            Field::req("to", "int", "New position."),
        ],
        example: r#"{"op":"move_modifier","object":"rounded","from":1,"to":0}"#,
    },
    OpSpec {
        op: "apply_modifier",
        summary: "Bakes a modifier into the object's mesh and removes it from the stack: the one at index on its own, or the whole evaluated stack with all. Ids may be renumbered.",
        fields: &[
            OBJECT,
            Field::opt("index", "int", "Stack position.").def("0"),
            Field::opt("all", "bool", "Bake the whole evaluated stack and clear it.").def("false"),
        ],
        example: r#"{"op":"apply_modifier","object":"rounded","all":true}"#,
    },
    OpSpec {
        op: "set_modifiers",
        summary: "Replaces the object's whole modifier stack (e.g. a stack saved from query include modifiers); an empty list clears it.",
        fields: &[
            OBJECT,
            Field::req("modifiers", "modifier[]", "The stack, as query with include [\"modifiers\"] returns it."),
        ],
        example: r#"{"op":"set_modifiers","object":"rounded","modifiers":[{"type":"bevel","width":0.05,"segments":2,"angle_deg":30},{"type":"subdivide","levels":1}]}"#,
    },
    OpSpec {
        op: "uv_unwrap",
        summary: "UV-unwraps the whole object into a corner UV layer (glTF convention, v down) and packs the charts into the unit square; the result's uv reports charts, seams and stretch. Ids do not change.",
        fields: &[
            OBJECT,
            Field::opt("method", "string", "auto: automatic low-distortion charts that also cut along seams; seams: cut only along seams (plus boundaries; non-disk charts are still cut); project: fast planar projection of faces grouped by normal direction (several times faster than auto, a little more stretch, more charts).")
                .def("\"auto\"")
                .enums(&["auto", "seams", "project"]),
            Field::opt("seams", "int[2][]", "Edges to cut, each as two vertex ids."),
            Field::opt("seams_select", "edge_selector", "More edges to cut, by rule, e.g. {\"edges\":\"border\",\"of\":{\"tag\":\"top\"}}; see \"edge_selector\"."),
            Field::opt("keep_seams", "bool", "Also keep the seams already in layer.").def("false"),
            Field::opt("margin", "number", "Gap between charts and to the border, in UV units.").def("0.005").range(0.0, 0.2),
            Field::opt("layer", "string", "Corner layer to write (uv0, uv1, ...).").def("\"uv0\""),
            Field::opt("flatten", "string", "isometric (least stretch) or conformal (least angle distortion).")
                .def("\"isometric\"")
                .enums(&["isometric", "conformal"]),
            Field::opt("rotate", "string", "Chart rotation while packing.")
                .def("\"arbitrary\"")
                .enums(&["arbitrary", "ninety", "none"]),
            Field::opt("max_deviation_deg", "number", "auto: allowed RMS normal deviation from a chart's developable proxy; smaller gives more, flatter charts.").def("12").above_up_to(0.0, 90.0),
            Field::opt("angle_limit_deg", "number", "project: largest angle between face normals in one chart (each face within about half of it of its projection direction); smaller gives more charts and less stretch.").def("66").above_up_to(0.0, 180.0),
            Field::opt("area_weight", "number", "project: 0 = every face counts the same when choosing projection directions, 1 = weighted by face area.").def("0").range(0.0, 1.0),
            Field::opt("use_marked_seams", "bool", "Cut at the object's marked seams (mark_seam).").def("true"),
            Field::opt("use_pins", "bool", "Keep pinned UVs (uv_pin) in place; pinned charts are not packed.").def("true"),
            Field::opt("quality", "string", "auto/seams: standard (fast; no worse than Blender's Smart UV Project on stretch and packing on the benchmark inputs, one known packing exception) or high (least stretch and fewest seams: no cuts at sharp edges, ARAP on every chart; slower).")
                .def("\"standard\"")
                .enums(&["standard", "high"]),
        ],
        example: r#"{"op":"uv_unwrap","object":"box","method":"auto","margin":0.01}"#,
    },
    OpSpec {
        op: "mark_seam",
        summary: "Marks (or clears) UV seams on edges; uv_unwrap cuts at marked seams in every method (method seams: only there). Seams stay with the object (session, undo, glTF export/import) and follow their edges through edits that keep edge ids; an op that rebuilds edges warns if it dropped any. With no edges/select/from_uv: the border of the selected faces, or the edges between selected vertices. The result's seams reports changed and total.",
        fields: &[
            OBJECT,
            Field::opt("edges", "int[2][]", "Edges, each as two vertex ids."),
            Field::opt("select", "edge_selector", "Edges by rule, e.g. {\"edges\":\"border\",\"of\":{\"tag\":\"top\"}} or {\"sharper_than_deg\":60}; see \"edge_selector\"."),
            Field::opt("from_uv", "string", "Mark the edges where this UV layer's islands meet (seams from islands), e.g. \"uv0\" of an imported model."),
            Field::opt("clear", "bool", "Clear the seams instead of marking them.").def("false"),
        ],
        example: r#"{"op":"mark_seam","object":"box","select":{"edges":"border","of":{"tag":"top"}}}"#,
    },
    OpSpec {
        op: "uv_pin",
        summary: "Pins (or unpins) UV corners of a layer: uv_unwrap keeps pinned UVs exactly where they are (a chart with two or more pins is flattened around them, one with a single pin is moved onto it; pinned charts are not packed) and uv_relax does not move them. With no vertices/all: the corners of the selected faces, or of the selected vertices. The result's pins reports changed and total.",
        fields: &[
            OBJECT,
            Field::opt("layer", "string", "UV layer (it must exist to pin).").def("\"uv0\""),
            Field::opt("vertices", "int[]", "Pin every corner at these vertices."),
            Field::opt("all", "bool", "Every corner of the object (with clear: unpin everything).").def("false"),
            Field::opt("clear", "bool", "Unpin instead of pin.").def("false"),
        ],
        example: r#"{"op":"uv_pin","object":"box","vertices":[0,1,2,3]}"#,
    },
    OpSpec {
        op: "uv_texel",
        summary: "Texel density of UV islands (UV size per surface size, in texels per metre at a texture resolution): measure (default) reports mean, min, max and spread (cv); equalize gives every island the mean density (Blender's Average Islands Scale); set gives every island a target density. With objects, one density across all of them. Islands scale about their centres without repacking; islands holding a pinned UV are left as they are (warned). The result's texel has the numbers after.",
        fields: &[
            Field::opt("object", "string", "Object name (or objects)."),
            Field::opt("objects", "string[]", "Several objects: one density across all of them."),
            Field::opt("layer", "string", "UV layer (must exist).").def("\"uv0\""),
            Field::opt("mode", "string", "measure, equalize or set.").def("\"measure\"").enums(&["measure", "equalize", "set"]),
            Field::opt("density", "number", "set: texels per metre at resolution (e.g. 512 at 1024: half a texture per metre)."),
            Field::opt("resolution", "int", "Texture size in texels the densities are given for.").def("1024").range(16.0, 16384.0),
        ],
        example: r#"{"op":"uv_texel","objects":["box","plank"],"mode":"equalize"}"#,
    },
    OpSpec {
        op: "uv_udim",
        summary: "Packs the UV islands over UDIM tiles, each island inside one tile (tile 1001 + k covers u in [k % 10, k % 10 + 1], v in [k / 10, k / 10 + 1], v up): balance spreads them over tiles by area, keep packs each island inside the tile it is in now (Blender's Pack Islands, closest UDIM). Islands keep their relative sizes, one scale for every tile (uv_texel equalize first evens density out); rotation and a margin per tile; pinned UVs move too (warned). The result's udim lists each tile: {tile, islands, efficiency}.",
        fields: &[
            OBJECT,
            Field::opt("layer", "string", "UV layer (must exist).").def("\"uv0\""),
            Field::opt("tiles", "int", "balance: tiles to fill (1001, 1002, ... ten per row).").def("4").range(1.0, 100.0),
            Field::opt("assign", "string", "balance or keep.").def("\"balance\"").enums(&["balance", "keep"]),
            Field::opt("margin", "number", "Gap between islands and to the tile border, in tile units.").def("0.005").range(0.0, 0.2),
        ],
        example: r#"{"op":"uv_udim","object":"box","tiles":2}"#,
    },
    OpSpec {
        op: "uv_lightmap",
        summary: "Writes lightmap UVs into a second UV layer (default uv1): charts that never overlap, packed into the unit square with a padding in texels at a lightmap resolution (Blender's Lightmap Pack). uv0 and other layers stay. The result's uv reports charts, stretch, pack efficiency and padding_px (the padding kept; a warning if less than asked).",
        fields: &[
            OBJECT,
            Field::opt("layer", "string", "Layer to write (not uv0, the texture UVs).").def("\"uv1\""),
            Field::opt("resolution", "int", "Lightmap resolution in texels (square).").def("1024").range(16.0, 16384.0),
            Field::opt("padding", "number", "Gap between charts and to the border, in texels at resolution.").def("2").range(0.0, 64.0),
            Field::opt("islands", "string", "auto: low-stretch charts (fewest seams); faces: one chart per face (Blender's Lightmap Pack); seams: the marked seams.")
                .def("\"auto\"")
                .enums(&["auto", "faces", "seams"]),
            Field::opt("quality", "string", "standard or high (as uv_unwrap).")
                .def("\"standard\"")
                .enums(&["standard", "high"]),
        ],
        example: r#"{"op":"uv_lightmap","object":"box","resolution":512,"padding":4}"#,
    },
    OpSpec {
        op: "uv_stitch",
        summary: "Stitches UV islands together along seam edges: both sides of each edge get the same UVs, after the smaller island of each pair is moved rigidly (rotation + translation) onto the other (Blender's Stitch). Pinned UVs never move. With no edges/select: the border of the selected faces, or the edges between selected vertices. The result's uv has the metrics after, stitched_edges and moved_islands.",
        fields: &[
            OBJECT,
            Field::opt("layer", "string", "UV layer (must exist).").def("\"uv0\""),
            Field::opt("edges", "int[2][]", "Edges, each as two vertex ids."),
            Field::opt("select", "edge_selector", "Edges by rule, e.g. {\"edges\":\"between\",\"a\":{\"tag\":\"top\"},\"b\":{\"tag\":\"side\"}}; see \"edge_selector\"."),
            Field::opt("snap_islands", "bool", "Move islands rigidly onto each other before merging the points (false: only merge the points, the islands stretch near the seam).").def("true"),
            Field::opt("clear_seams", "bool", "Clear the marked seams of the stitched edges.").def("true"),
        ],
        example: r#"{"op":"uv_stitch","object":"box","select":{"edges":"border","of":{"tag":"top"}}}"#,
    },
    OpSpec {
        op: "uv_align",
        summary: "Aligns UVs: rotate (default) turns each island so its edges follow the u and v axes, keeping its centre (Blender's Align Rotation); straighten puts the selected UV points on one line, the same u or v (Blender's Align). Pinned UVs never move: rotate skips islands holding a pin, straighten runs the line through the pinned points. The result's uv has the metrics after, moved_islands and moved_corners.",
        fields: &[
            OBJECT,
            Field::opt("layer", "string", "UV layer (must exist).").def("\"uv0\""),
            Field::opt("mode", "string", "rotate or straighten.").def("\"rotate\"").enums(&["rotate", "straighten"]),
            Field::opt("axis", "string", "straighten: u (same u), v (same v) or auto (the axis the points spread least along).").def("\"auto\"").enums(&["auto", "u", "v"]),
            Field::opt("selected_only", "bool", "Only the selected faces' islands (rotate) or UV points (straighten). Default false for rotate, true for straighten."),
        ],
        example: r#"{"op":"uv_align","object":"box","mode":"rotate"}"#,
    },
    OpSpec {
        op: "uv_relax",
        summary: "Relaxes existing UVs towards the 3D shape (as-rigid-as-possible), island by island: less stretch, never new flipped triangles; pins stay, islands keep their size and place (Blender's Minimize Stretch). The result's uv has the metrics after and l2_stretch_before.",
        fields: &[
            OBJECT,
            Field::opt("layer", "string", "UV layer to relax (must exist).").def("\"uv0\""),
            Field::opt("iterations", "int", "Most iterations per island; an island stops early once nothing moves.").def("20").range(1.0, 1000.0),
            Field::opt("selected_only", "bool", "Only the selected faces' UVs move (with a vertex selection: faces whose vertices are all selected).").def("false"),
        ],
        example: r#"{"op":"uv_relax","object":"box","iterations":30}"#,
    },
    OpSpec {
        op: "select",
        summary: "Sets the object's selection (faces or vertices) by direction, region, ids or topology; edit ops then act on it. Not recorded in undo history.",
        fields: &[
            OBJECT,
            Field::req("select", "selector", "What to select: an object with exactly one selector key (see \"selector\")."),
            Field::opt("mode", "string", "How the new set combines with the current selection: replace, add (union), subtract, intersect (add/subtract/intersect need the same domain; none/invert/grow/shrink only with replace).")
                .def("\"replace\"")
                .enums(&["replace", "add", "subtract", "intersect"]),
        ],
        example: r#"{"op":"select","object":"box","select":{"faces_facing":[0,1,0],"within_deg":10}}"#,
    },
    OpSpec {
        op: "query",
        summary: "Reads information without changing anything. Without object (or with objects), a scene table: one row per object with what include asks for (default bbox and closed).",
        fields: &[
            Field::opt("object", "string", "Object name: that object's detail. Default: none (a scene table)."),
            Field::opt("objects", "string | string[]", "Scene table: \"*\" (every object, the default without object) or object names. One row per object {name, bbox [min,max], tris and shells (counts), volume, area, closed, valid (validate), tags {tag: faces}}: include takes bbox, counts, volume, area, closed, validate, tags (default [\"bbox\",\"closed\"]). [\"counts\",\"tags\"] checks every asset's parts in one call."),
            Field::opt("include", "string[]", "What to report. Default [\"counts\",\"bbox\",\"selection\"] for one object, [\"bbox\",\"closed\"] for a scene table; [\"objects\"] (no object) lists objects and skeletons. tags maps each face tag present to its face count; faces lists each face's tags. seams: {count, edges (vertex id pairs), pinned (pinned corners per UV layer)}. shading: {flat_faces, smooth_faces, sharp_edges, custom_normals, winding_conflicts, edges (sharp, vertex id pairs)}. bbox is what export writes: for an object with modifiers the evaluated stack, plus cage_bbox for its own mesh (the cage, which edits and selectors act on). counts are the cage's (ids index it), plus counts.evaluated {vertices, edges, faces, triangles} of the stack when there is one. volume (or area) adds area, closed (no boundary loops) and, when closed, volume (signed: negative when faces point inwards; shells are summed, so overlapping shells count twice), of what export writes. closed alone adds only closed; valid is validate.")
                .enums(&["counts", "bbox", "selection", "faces", "vertices", "validate", "valid", "objects", "modifiers", "tags", "volume", "area", "closed", "seams", "shading", "transform"]),
            Field::opt("faces", "int[]", "Faces for the faces detail. Default: the face selection, else all."),
            Field::opt("vertices", "int[]", "Vertices for the vertices detail. Default: the selection's vertices, else all."),
            Field::opt("limit", "int", "Most faces / vertices listed.").def("256"),
        ],
        example: r#"{"op":"query","object":"box","include":["counts","bbox","faces"],"limit":50}"#,
    },
    OpSpec {
        op: "import_gltf",
        summary: "Imports .glb / .gltf (embedded buffers) given as base64: one object per mesh node, one skeleton per skin.",
        fields: &[
            Field::req("data", "base64", "The file bytes."),
            Field::opt("name", "string", "Name of a single object, or prefix (name/node) for several. Default: the node names."),
            Field::opt("keep_nodes", "bool", "Keep the file's node tree: parents, empties, cameras, lights, shared meshes (as linked duplicates; editing one leaves the others) and instances. false: one plain mesh object per mesh node, in place. A flat file (every mesh node a root, no cameras, lights or instances) reads the same either way.").def("true"),
        ],
        example: r#"{"op":"import_gltf","data":"Z2xURgIAAAA...","name":"hero"}"#,
    },
    OpSpec {
        op: "import_obj",
        summary: "Imports Wavefront OBJ text given as base64, as one object (quads stay quads).",
        fields: &[
            Field::req("data", "base64", "The file bytes."),
            Field::opt("name", "string", "Object name.").def("\"obj\""),
        ],
        example: r#"{"op":"import_obj","data":"diAwIDAgMAp2IDEgMCAwCnYgMSAxIDAKdiAwIDEgMApmIDEgMiAzIDQK","name":"quad"}"#,
    },
    OpSpec {
        op: "export_glb",
        summary: "Exports objects (default all) with their skeletons and materials as binary glTF, returned base64 in glb_base64, with stats {tris, vertices, bbox, glb_bytes}.",
        fields: &[
            Field::opt("objects", "string[]", "Object names. Default: all objects. Hidden objects (set_visibility) are left out."),
            Field::opt("normals", "string", "Normals written: object (each object's shading: custom normals, else flat faces and sharp edges; auto for an object never shaded), auto (hard edges sharper than angle_deg, smooth elsewhere), flat (faceted), smooth, or keep (normals stored by an unedited import, else smooth). auto and smooth also keep sharp edges and flat faces hard.")
                .def("\"object\"")
                .enums(&["object", "auto", "flat", "smooth", "keep"]),
            Field::opt("angle_deg", "number", "auto (and object, for objects without shading): edges whose faces meet at more than this many degrees are hard.").def("30").range(0.0, 180.0),
            Field::opt("path", "string", "Where to write the file. The core echoes it; the meshforge CLI writes the GLB there (and drops the base64)."),
            Field::opt("apply_modifiers", "bool", "Export the meshes with their modifier stacks evaluated (false: the cage meshes).").def("true"),
            Field::opt("pose_clip", "bool", "Also write the current pose (see pose) as a one-key animation clip named pose, so three.js or Blender show it; the mesh and skin stay in bind pose. Needs a posed object among the exported ones.").def("false"),
            Field::opt("animations", "bool", "Write the session's actions over the exported objects and skeletons as glTF animations (joint and object TRS, shape-key weights). Shape keys are always written, as morph targets.").def("true"),
            Field::opt("morph_normals", "bool", "Write NORMAL offsets with each morph target.").def("true"),
            Field::opt("max_influences", "int", "Skin influences per vertex: 4 (what three.js reads) or 8 (adds JOINTS_1).").def("4"),
            Field::opt("include_hidden", "bool", "Also export hidden objects (set_visibility).").def("false"),
            Field::opt("instancing", "string", "How scatter instances are written: nodes (one node per copy, read everywhere) or gpu (EXT_mesh_gpu_instancing: one node with a table, much smaller; needs a viewer with the extension, such as three.js). The mesh is stored once in both. nodes takes at most 65536 copies.").def("\"nodes\"").enums(&["nodes", "gpu"]),
        ],
        example: r#"{"op":"export_glb","objects":["box"],"normals":"auto","path":"out/box.glb"}"#,
    },
    OpSpec {
        op: "undo",
        summary: "Reverts the last recorded commands; the result lists them in reverted. The history keeps 256 steps (about 256 MB) by default.",
        fields: &[STEPS],
        example: r#"{"op":"undo","steps":1}"#,
    },
    OpSpec {
        op: "redo",
        summary: "Re-applies undone commands; the result lists them in reapplied. A new recorded command clears the redo history.",
        fields: &[STEPS],
        example: r#"{"op":"redo","steps":1}"#,
    },
    OpSpec {
        op: "set_limits",
        summary: "Sets the face budgets, checked before allocating: max_faces (default 200000), the largest face count one object may reach through any command, and max_total_faces (default 1000000), the most faces all objects may have together. Without fields it reports the limits and the current total_faces. Also sets default_reply, the session's result form. Not recorded in undo history.",
        fields: &[
            Field::opt("max_faces", "int", "Face budget per object. Omitted: unchanged.").range(1.0, 16777216.0),
            Field::opt("max_total_faces", "int", "Face budget for all objects together. Omitted: unchanged.").range(1.0, 67108864.0),
            Field::opt("default_reply", "string", "Session-wide result form for commands without a \"reply\" key: full, or brief (one short line per command plus a final per-object summary: tris, shells, boundary_loops, bbox; errors stay full). Omitted: unchanged.")
                .enums(&["full", "brief"]),
        ],
        example: r#"{"op":"set_limits","max_faces":500000}"#,
    },
    OpSpec {
        op: "inset",
        summary: "Shrinks faces inside their outline by thickness, joined by a ring of quads, then moves them depth along their normals; selects the inset faces.",
        fields: &[
            OBJECT,
            FACES_SEL,
            Field::req("thickness", "number", "How far the outline moves inwards; too large folds faces (invalid_argument gives the largest that fits).").at_least(0.0),
            Field::opt("depth", "number", "Then move the inset faces along their normals; negative = into the surface (panels, recesses).").def("0"),
            Field::opt("individual", "bool", "Inset each face on its own instead of the faces as one region.").def("false"),
        ],
        example: r#"{"op":"inset","object":"crate","faces":[3],"thickness":0.08,"depth":-0.03}"#,
    },
    OpSpec {
        op: "displace",
        summary: "Moves vertices along their normals by seeded fractal noise (rocks, foliage, terrain); the same seed gives the same shape on every run.",
        fields: &[
            OBJECT,
            Field::req("noise", "object", "Noise settings ({} for all defaults).").children(&[
                Field::opt("seed", "int", "Seed.").def("0"),
                Field::opt("amplitude", "number", "Peak offset in world units.").def("0.1"),
                Field::opt("frequency", "number", "Bumps per world unit (first octave).").def("1").positive(),
                Field::opt("octaves", "int", "Octaves; more = finer detail.").def("1").range(1.0, 8.0),
                Field::opt("lacunarity", "number", "Frequency multiplier per octave.").def("2").positive(),
                Field::opt("gain", "number", "Amplitude multiplier per octave.").def("0.5"),
            ]),
            Field::opt("faces", "int[]", "Displace only the vertices of these faces. Default: the whole object."),
            Field::opt("vertices", "int[]", "Displace only these vertices."),
        ],
        example: r#"{"op":"displace","object":"rock","noise":{"seed":7,"amplitude":0.08,"frequency":2,"octaves":3}}"#,
    },
    OpSpec {
        op: "set_material",
        summary: "Creates or updates a named PBR material (factors, texture maps from load_image, emissive, alpha mode) and assigns it to every face of the object, its face selection, or given faces. Values not given keep their current value. Returns material and assigned_faces.",
        fields: &[
            OBJECT,
            Field::opt("name", "string", "Material name; an existing one is reused and updated by the values given. Default: the object name."),
            Field::opt("color", "number[3|4]", "Linear [r,g,b] or [r,g,b,a], each 0..=1. New materials default to 0.8 grey.").range(0.0, 1.0),
            Field::opt("metallic", "number", "Metallic factor (new materials: 0).").range(0.0, 1.0),
            Field::opt("roughness", "number", "Roughness factor (new materials: 0.8).").range(0.0, 1.0),
            Field::opt("target", "string", "object (every face) or selection (the face selection).")
                .def("\"object\"")
                .enums(&["selection", "object"]),
            Field::opt("faces", "int[]", "Assign to these faces only."),
            Field::opt("base_color_texture", "object", "Base colour map {image, uv?, offset?, scale?, rotation_deg?, wrap_u?, wrap_v?, filter?, min_filter?} (sRGB; multiplied by color).").children(TEXTURE_SLOT_FIELDS),
            Field::opt("metallic_roughness_texture", "object", "Metallic-roughness map (roughness in G, metallic in B; multiplied by the factors). Same keys as base_color_texture.").children(TEXTURE_SLOT_FIELDS),
            Field::opt("normal_texture", "object", "Tangent-space normal map (glTF/MikkTSpace convention); strength is the bump scale. Same keys as base_color_texture.").children(TEXTURE_SLOT_FIELDS),
            Field::opt("occlusion_texture", "object", "Ambient occlusion map (R channel); strength 0..=1. Same keys as base_color_texture.").children(TEXTURE_SLOT_FIELDS),
            Field::opt("emissive_texture", "object", "Emissive map (sRGB; multiplied by emissive). Same keys as base_color_texture.").children(TEXTURE_SLOT_FIELDS),
            Field::opt("anisotropy_texture", "object", "Anisotropy direction map (KHR_materials_anisotropy: R, G the direction in the tangent frame from -1..1 as 0..1, B strength; hair flow). Same keys as base_color_texture.").children(TEXTURE_SLOT_FIELDS),
            Field::opt("anisotropy_strength", "number", "Anisotropy strength (KHR_materials_anisotropy). Default 1 with an anisotropy_texture, else 0.").range(0.0, 1.0),
            Field::opt("anisotropy_rotation", "number", "Rotation of the anisotropy direction from the tangent, radians.").def("0").range(-1e3, 1e3),
            Field::opt("clear_textures", "string[]", "Texture maps to remove from the material.")
                .enums(&["base_color", "metallic_roughness", "normal", "occlusion", "emissive", "anisotropy"]),
            Field::opt("emissive", "number[3]", "Linear emissive colour [r,g,b], each 0..=1 (new materials: black).").range(0.0, 1.0),
            Field::opt("emissive_strength", "number", "Multiplies emissive (KHR_materials_emissive_strength).").def("1").range(0.0, 1e6),
            Field::opt("alpha_mode", "string", "opaque, mask (cut out where alpha < alpha_cutoff: leaves, fences) or blend. Default: blend when the colour's alpha is below 1, else opaque.")
                .enums(&["opaque", "mask", "blend"]),
            Field::opt("alpha_cutoff", "number", "Alpha below this is cut out with alpha_mode mask.").def("0.5").range(0.0, 1.0),
            Field::opt("double_sided", "bool", "Render both sides of each face (leaves, cloth, cards).").def("false"),
        ],
        example: r#"{"op":"set_material","object":"crate","name":"wood","color":[0.55,0.38,0.2],"metallic":0,"roughness":0.8}"#,
    },
    OpSpec {
        op: "duplicate",
        summary: "Copies an object (geometry, materials, selection) to a new object, optionally transformed like transform with target object.",
        fields: &[
            Field::req("object", "string", "Source object."),
            Field::opt("name", "string", "New name. Default: the source name made unique (crate.1)."),
            Field::opt("translate", "number[3]", "Translation of the copy."),
            Field::opt("rotate_deg", "number[3]", "Rotation of the copy, Euler degrees X then Y then Z."),
            Field::opt("scale", "number | number[3]", "Scale of the copy."),
            Field::opt("pivot", "string | number[3]", "Pivot for scale and rotation.")
                .def("\"centroid\"")
                .enums(&["centroid", "bbox_center", "origin"]),
            Field::opt("linked", "bool", "Share the source's mesh instead of copying it: stored once in memory and in glTF.").def("false"),
            Field::opt("on_edit", "string", "With linked: what a later edit of one of them does: all (every object sharing the mesh changes) or single_user (the edited one gets a mesh of its own). See set_linked_edit.").def("\"all\"").enums(&["all", "single_user"]),
        ],
        example: r#"{"op":"duplicate","object":"crate","name":"crate2","translate":[1.5,0,0],"rotate_deg":[0,30,0]}"#,
    },
    OpSpec {
        op: "join",
        summary: "Merges two or more objects into one (parts stay separate shells and keep materials, UVs and attributes); the sources are removed unless keep_sources.",
        fields: &[
            Field::req("objects", "string[]", "Objects to join (at least 2), in order."),
            Field::opt("name", "string", "Name of the result. Default: the first object's name."),
            Field::opt("keep_sources", "bool", "Keep the source objects.").def("false"),
        ],
        example: r#"{"op":"join","objects":["crate","crate2"],"name":"crates"}"#,
    },
    OpSpec {
        op: "boolean",
        summary: "Replaces object by object <mode> with (exact arithmetic). Both must be closed; with is left unchanged. Every id of object is renumbered and its selection cleared.",
        fields: &[
            Field::req("object", "string", "The object that receives the result."),
            Field::req("with", "string", "The second operand (unchanged; delete_object it if it was only a cutter)."),
            Field::req("mode", "string", "union, difference (object minus with) or intersection.")
                .enums(&["union", "difference", "intersection"]),
        ],
        example: r#"{"op":"boolean","object":"plate","with":"drill","mode":"difference"}"#,
    },
    OpSpec {
        op: "checkpoint",
        summary: "Saves the whole scene (objects, selections, modifiers, skeletons, materials) under a name, to restore later; an existing name is replaced. Cheap: unchanged objects are shared, not copied. Not an undo step. Checkpoints are bounded (512 MB, 64 by default) and never dropped automatically: over the cap fails with checkpoint_limit.",
        fields: &[Field::req("name", "string", "Checkpoint name, e.g. before_bevel.")],
        example: r#"{"op":"checkpoint","name":"before_bevel"}"#,
    },
    OpSpec {
        op: "restore",
        summary: "Puts the whole scene back to a checkpoint as one undo step (undo returns to the state before restore). The checkpoint is kept, so you can restore it again. Objects unchanged since the checkpoint cost nothing.",
        fields: &[Field::req("name", "string", "Checkpoint name.")],
        example: r#"{"op":"restore","name":"before_bevel"}"#,
    },
    OpSpec {
        op: "list_checkpoints",
        summary: "Lists the checkpoints (name, objects, bytes only that checkpoint holds) with the store's total bytes and caps.",
        fields: &[],
        example: r#"{"op":"list_checkpoints"}"#,
    },
    OpSpec {
        op: "drop_checkpoint",
        summary: "Deletes a checkpoint and frees what only it holds. Not undoable.",
        fields: &[Field::req("name", "string", "Checkpoint name.")],
        example: r#"{"op":"drop_checkpoint","name":"before_bevel"}"#,
    },
    OpSpec {
        op: "tag",
        summary: "Adds a tag to faces (default: the face selection), so {\"tag\":name} selects them later; tags follow their faces through edits. Your own names (handle, seat) or a built-in one.",
        fields: &[
            OBJECT,
            Field::req("name", "string", "Tag name: 1-32 of a-z, 0-9, _ and -, starting with a letter."),
            FACES_SEL,
        ],
        example: r#"{"op":"tag","object":"mug","name":"handle"}"#,
    },
    OpSpec {
        op: "untag",
        summary: "Removes a tag from faces (default: the face selection; select {\"tag\":name} first to remove it everywhere).",
        fields: &[
            OBJECT,
            Field::req("name", "string", "Tag name."),
            FACES_SEL,
        ],
        example: r#"{"op":"untag","object":"mug","name":"handle","faces":[3]}"#,
    },
    OpSpec {
        op: "import_stl",
        summary: "Imports an STL file (binary or ASCII) given as base64, as one object: corners within weld_distance are welded into a half-edge mesh. The result's import block reports format, triangles, vertices, watertight and any repair (non-manifold edges cut, vertices split, degenerate triangles dropped, open boundary edges), with a warning when the input was not a clean closed mesh.",
        fields: &[
            Field::req("data", "base64", "The file bytes."),
            Field::opt("name", "string", "Object name (must be new).").def("\"stl\""),
            Field::opt("weld_distance", "number", "Weld corners closer than this; 0 joins only identical corners.").def("1e-5").at_least(0.0),
            Field::opt("z_up", "bool", "The file is Z-up (3D printing, CAD): turn it to Y-up.").def("false"),
        ],
        example: r#"{"op":"import_stl","data":"c29saWQgdApmYWNldCBub3JtYWwgMCAwIDEKb3V0ZXIgbG9vcAp2ZXJ0ZXggMCAwIDAKdmVydGV4IDEgMCAwCnZlcnRleCAwIDEgMAplbmRsb29wCmVuZGZhY2V0CmVuZHNvbGlkIHQK","name":"tri"}"#,
    },
    OpSpec {
        op: "export_stl",
        summary: "Exports objects (default all) as one binary STL (triangulated, facet normals; no materials or UVs), returned base64 in stl_base64, with stl_bytes and stats {tris, vertices, bbox}.",
        fields: &[
            Field::opt("objects", "string[]", "Object names. Default: all objects. Hidden objects (set_visibility) are left out."),
            Field::opt("apply_modifiers", "bool", "Export the meshes with their modifier stacks evaluated (false: the cage meshes).").def("true"),
            Field::opt("z_up", "bool", "Write Z-up (for slicers and CAD): (x, y, z) -> (x, -z, y).").def("false"),
            Field::opt("path", "string", "Where to write the file. The core echoes it; the meshforge CLI writes the STL there (and drops the base64)."),
            Field::opt("posed", "bool", "Write posed objects (see pose) in their pose, for a 3D print of a posed figure (false: the bind pose).").def("false"),
            Field::opt("include_hidden", "bool", "Also export hidden objects (set_visibility).").def("false"),
        ],
        example: r#"{"op":"export_stl","objects":["tri"],"z_up":true,"path":"out/tri.stl"}"#,
    },
    OpSpec {
        op: "helix",
        summary: "A helix rising along +Y from (radius, 0, 0): by default a tube swept along it (a spring, coil, spiral handle) as a new object with closed ends; with output \"path\" no object, only its points (points, path_length) for use as a sweep path. Refuses tubes that would cut into themselves.",
        fields: &[
            Field::opt("name", "string", "Object name (must be new). Default: helix, made unique."),
            Field::opt("radius", "number", "Start radius (axis to path).").def("0.5").positive(),
            Field::opt("pitch", "number", "Rise per turn.").def("0.25").positive(),
            Field::opt("turns", "number", "Number of turns (fractions allowed).").def("3").positive(),
            Field::opt("taper", "number", "End radius as a fraction of radius (1 straight, 0.5 narrowing).").def("1").at_least(0.0),
            Field::opt("handedness", "string", "right: counter-clockwise seen from above while rising (standard); left: clockwise.").def("\"right\"").enums(&["right", "left"]),
            Field::opt("segments_per_turn", "int", "Path segments per turn.").def("32").range(3.0, 4096.0),
            Field::opt("center", "number[3]", "Moves the result here.").def("[0,0,0]"),
            Field::opt("tube_radius", "number", "Tube radius: below the smallest helix radius, and 2*tube_radius below pitch when turns > 1.").def("0.05").positive(),
            Field::opt("tube_segments", "int", "Segments around the tube.").def("8").range(3.0, 1024.0),
            Field::opt("capped", "bool", "Close the tube ends.").def("true"),
            Field::opt("output", "string", "tube: a new object; path: only the points (no object).").def("\"tube\"").enums(&["tube", "path"]),
        ],
        example: r#"{"op":"helix","name":"spring","radius":0.3,"pitch":0.15,"turns":6,"tube_radius":0.03}"#,
    },
    OpSpec {
        op: "thread",
        summary: "A threaded rod along Y (a bolt shaft), centred on the origin: a closed manifold shell with a trapezoid screw thread between radius - depth and radius. Join a cylinder or cube on top for the head.",
        fields: &[
            Field::opt("name", "string", "Object name (must be new). Default: thread, made unique."),
            Field::opt("radius", "number", "Major (crest) radius.").def("0.25").positive(),
            Field::opt("length", "number", "Rod length along Y.").def("1").positive(),
            Field::opt("pitch", "number", "Crest to crest along Y.").def("0.1").positive(),
            Field::opt("depth", "number", "Thread depth, crest to root; below radius. Default 0.6 x pitch.").positive(),
            Field::opt("segments", "int", "Vertices around.").def("32").range(8.0, 1024.0),
            Field::opt("rows_per_pitch", "int", "Vertex rows per pitch (more = sharper crests).").def("12").range(4.0, 256.0),
            Field::opt("handedness", "string", "right (standard screws) or left.").def("\"right\"").enums(&["right", "left"]),
            Field::opt("runout", "bool", "Fade the thread out over one pitch at each end (plain round ends).").def("true"),
            Field::opt("center", "number[3]", "Moves the result here.").def("[0,0,0]"),
        ],
        example: r#"{"op":"thread","name":"bolt","radius":0.1,"length":0.6,"pitch":0.05}"#,
    },
    OpSpec {
        op: "sweep",
        summary: "Adds an object: a closed 2D profile swept along a 3D path with rotation-minimizing frames (no unwanted twist), mitred at corners. Open paths get caps; closed paths join seamlessly. The result's face_groups gives the side, cap_start and cap_end face ids. Faces: (path segments x smooth) x profile points, + 2 caps.",
        fields: &[
            Field::req("profile", "number[2][]", "Closed outline [[x,y],...], 3+ points, either winding, not repeating the first point; x runs across the path, y along up."),
            Field::req("path", "number[3][]", "Path points [[x,y,z],...] in order (2+, 3+ when closed). Repeated points are dropped; turns over 175 degrees are an error."),
            Field::opt("name", "string", "Object name (must be new). Default: sweep, made unique."),
            Field::opt("closed", "bool", "The path is a loop (last point joins the first; no caps). Also inferred when the last point repeats the first.").def("false"),
            Field::opt("smooth", "int", "Round the path into a Catmull-Rom curve through its points, with this many samples per segment (8 is plenty). Default: the polyline as given, with mitred corners.").range(0.0, 64.0),
            Field::opt("twist_deg", "number", "Twist about the path from start to end, degrees (closed paths: a multiple of 360).").def("0"),
            Field::opt("scale", "number | number[2]", "Profile scale: one number, or [start, end] for a taper (linear along the path; closed paths: one number).").def("1"),
            Field::opt("caps", "bool", "Close the ends of an open path.").def("true"),
            Field::opt("up", "number[3]", "Where the profile's +y points at the start (projected across the path). Default [0,1,0], or [0,0,1] when the path starts along Y."),
            Field::opt("tight_turns", "string", "Where the profile is wider than the path's turn radius: clamp shrinks it there so the surface does not fold; warn keeps the size. Both warn.")
                .def("\"clamp\"")
                .enums(&["clamp", "warn"]),
        ],
        example: r#"{"op":"sweep","name":"rail","profile":[[-0.03,-0.02],[0.03,-0.02],[0.03,0.02],[-0.03,0.02]],"path":[[0,1,0],[1,1,0],[1,1,1]],"smooth":8}"#,
    },
    OpSpec {
        op: "pipe",
        summary: "Adds an object: a circle swept along a path (a rod, or a hollow tube with inner_radius). Also accepted as op tube. Same path rules and face_groups as sweep. Faces: (path segments x smooth) x segments (x2 when hollow), + caps (2, or 2 x segments when hollow).",
        fields: &[
            Field::req("path", "number[3][]", "Path points [[x,y,z],...] in order (2+, 3+ when closed)."),
            Field::req("radius", "number", "Outer radius.").positive(),
            Field::opt("name", "string", "Object name (must be new). Default: pipe, made unique."),
            Field::opt("inner_radius", "number", "Makes it hollow with this inner radius (below radius); the caps become rings. Default: solid.").positive(),
            Field::opt("segments", "int", "Segments around.").def("16").range(3.0, 4096.0),
            Field::opt("closed", "bool", "The path is a loop (no caps).").def("false"),
            Field::opt("smooth", "int", "Catmull-Rom samples per path segment (8 is plenty). Default: the polyline, mitred at corners.").range(0.0, 64.0),
            Field::opt("scale", "number | number[2]", "Radius scale: one number, or [start, end] for a taper (closed paths: one number).").def("1"),
            Field::opt("caps", "bool", "Close the ends of an open path.").def("true"),
            Field::opt("tight_turns", "string", "Where the radius is larger than the path's turn radius: clamp shrinks it there so the surface does not fold; warn keeps the size. Both warn.")
                .def("\"clamp\"")
                .enums(&["clamp", "warn"]),
        ],
        example: r#"{"op":"pipe","name":"handle","path":[[0.5,0.2,0],[0.75,0.2,0],[0.75,0.8,0],[0.5,0.8,0]],"radius":0.04,"segments":12,"smooth":6}"#,
    },
    OpSpec {
        op: "revolve",
        summary: "Spins a 2D profile of [r, y] points around an axis into a new object (lathe; \"op\":\"lathe\" also works): vases, mugs, lamp posts, pawns, barrels. r = 0 ends become poles, other open ends get caps; faces are tagged side, inner, cap_bottom (bottom + cap), cap_top (top + cap): select them with {\"tag\":\"cap_top\"}.",
        fields: &[
            Field::req("profile", "number[2][]", "Outline as [r, y] points, r = distance from the axis (>= 0), y = height along it. Only the first and last point may have r = 0. Direction does not matter."),
            Field::opt("name", "string", "Object name. Default: revolve, made unique."),
            Field::opt("segments", "int", "Steps around.").def("24").range(1.0, 4096.0),
            Field::opt("angle_deg", "number", "Sweep angle; below 360 the two ends stay open.").def("360").range(0.01, 360.0),
            Field::opt("axis", "string", "Axis the profile's y runs along.").def("\"y\"").enums(&["x", "y", "z"]),
            Field::opt("closed", "bool", "The profile is a closed loop (a ring, or a solid closed along one axis segment).").def("false"),
            Field::opt("caps", "bool", "Cap open ends that are off the axis (full turns only).").def("true"),
            Field::opt("sharp", "int[]", "Profile point indices with a hard crease; stores normals (export_glb with normals keep uses them; auto picks creases by angle)."),
            Field::opt("center", "number[3]", "Translation applied after construction.").def("[0,0,0]"),
        ],
        example: r#"{"op":"revolve","name":"vase","profile":[[0,0],[0.3,0],[0.4,0.3],[0.15,0.8],[0.2,1]],"segments":24}"#,
    },
    OpSpec {
        op: "loft",
        summary: "Skins two or more closed cross-sections into a new object: sword blades, tree trunks, bottles, table legs. Sections with fewer points are resampled to match (corners kept); faces are tagged side, cap_start and cap_end (both also cap): select them with {\"tag\":\"cap_end\"}.",
        fields: &[
            Field::req("sections", "section[]", "At least 2 sections in order, each {points?, y?, offset?, scale?, rotate_deg?}: points = closed [x, z] outline (default: the previous section's; the first must give it), y = height (default the index), offset = [x,y,z] added, scale = number or [sx, sz] (default 1, != 0), rotate_deg = twist around Y in degrees, or [rx,ry,rz] Euler degrees to tilt."),
            Field::opt("name", "string", "Object name. Default: loft, made unique."),
            Field::opt("caps", "bool", "Close both ends with flat polygons.").def("true"),
        ],
        example: r#"{"op":"loft","name":"blade","sections":[{"points":[[-0.04,0],[0,-0.008],[0.04,0],[0,0.008]],"y":0},{"y":0.7,"scale":0.8},{"y":0.85,"scale":0.05}]}"#,
    },
    OpSpec {
        op: "animal",
        summary: "A four-legged animal in one call, facing +z, standing on y = 0: one smooth skinned body with eyes, one 1024 px coat texture, a skeleton named by joint role (extras.role), clips idle and walk (made to move at creature.walk_speed_mps), and <name>_far (hidden, a quarter of the triangles, same texture and skeleton). Dials are 0..1 (0.5 = average); numbers out of range are clamped and named in warnings.",
        fields: &[
            Field::opt("name", "string", "Object name. Default: the species, made unique."),
            Field::opt("version", "int", "The look: 2 (since 0.8.0), or 1 for the animals of meshforge 0.7.0.").def("2"),
            Field::opt("species", "string", "Which animal.").enums(&["dog", "cat", "fox"]).def("\"dog\""),
            Field::opt("seed", "int", "Picks the coat pattern's variation.").def("0").range(0.0, 4294967295.0),
            Field::opt("height", "number", "Height at the withers, metres. Default: dog 0.55, cat 0.28, fox 0.38.").range(animal::HEIGHT.0, animal::HEIGHT.1),
            Field::opt("leg_length", "number", "Dial, 0.5 = average.").def("0.5").range(animal::DIAL.0, animal::DIAL.1),
            Field::opt("body_length", "number", "Dial, 0.5 = average.").def("0.5").range(animal::DIAL.0, animal::DIAL.1),
            Field::opt("girth", "number", "Dial, 0.5 = average.").def("0.5").range(animal::DIAL.0, animal::DIAL.1),
            Field::opt("chest_depth", "number", "Dial, 0.5 = average.").def("0.5").range(animal::DIAL.0, animal::DIAL.1),
            Field::opt("neck_length", "number", "Dial, 0.5 = average.").def("0.5").range(animal::DIAL.0, animal::DIAL.1),
            Field::opt("muzzle_length", "number", "Dial, 0.5 = average.").def("0.5").range(animal::DIAL.0, animal::DIAL.1),
            Field::opt("head_size", "number", "Scale, 1 = unchanged.").def("1").range(animal::HEAD_SIZE.0, animal::HEAD_SIZE.1),
            Field::opt("eye_size", "number", "Scale, 1 = unchanged.").def("1").range(animal::EYE_SIZE.0, animal::EYE_SIZE.1),
            Field::opt("ear_size", "number", "Scale, 1 = unchanged.").def("1").range(animal::EAR_SIZE.0, animal::EAR_SIZE.1),
            Field::opt("tail_length", "number", "Scale, 1 = unchanged.").def("1").range(animal::TAIL_LENGTH.0, animal::TAIL_LENGTH.1),
            Field::opt("ear_shape", "string", "Default per species.").enums(&["pointed", "round", "floppy"]),
            Field::opt("tail_curl", "number", "Amount, 0 = none. Default per species.").range(animal::DIAL.0, animal::DIAL.1),
            Field::opt("coat", "string", "Main colour, #rrggbb. Default per species."),
            Field::opt("coat2", "string", "Pattern colour, #rrggbb. Default by pattern: a darker coat for stripes, saddle and spots, else pale; per species in version 1."),
            Field::opt("pattern", "string", "Coat pattern in coat2. Default: dog and fox belly, cat stripes.").enums(&["solid", "belly", "saddle", "patches", "spots", "stripes", "socks"]),
            Field::opt("pattern_amount", "number", "Amount, 0 = none.").def("1").range(animal::DIAL.0, animal::DIAL.1),
            Field::opt("eye_color", "string", "Iris, #rrggbb."),
        ],
        example: r##"{"op":"animal","species":"dog","leg_length":0.3,"ear_shape":"pointed","coat":"#3b2a22"}"##,
    },
    OpSpec {
        op: "asset",
        summary: "A whole textured prop in one call: closed parts on y = 0 filling size, metre UVs. Facing: fence along x, bridge spans x, staircase rises to -z, sword/axe head up, shield, chest and stall face +z, boat bow +z. Part tags (new_tags; {\"tag\":\"legs\"}): chair seat/legs/backrest/arms, table tabletop/legs/apron, stool seat/legs/rungs, barrel body/lid/hoops, crate body/frame/braces, house walls/roof/door/windows/chimney, fence posts/rails/pickets, lamp_post base/pole/lamp/lamp_cap, staircase treads/stringers/posts/handrails, bridge planks/beams/posts/handrails, potion_bottle bottle/liquid/cork, sword blade/guard/grip/pommel, axe handle/head, shield board/boss/rim, tree trunk/branches/leaves/coconuts, rock rocks, treasure_chest body/lid/bands/lock, lantern frame/panes/candle/flame/handle, boat hull/gunwales/seats/oars, market_stall posts/counter/awning/goods, well stones/water/posts/windlass/bucket/roof.",
        fields: &[
            Field::req("kind", "string", "What to build.").enums(&["chair", "table", "stool", "barrel", "crate", "house", "fence", "lamp_post", "staircase", "bridge", "potion_bottle", "sword", "axe", "shield", "tree", "rock", "treasure_chest", "lantern", "boat", "market_stall", "well"]),
            Field::opt("name", "string", "Object name. Default: the kind, made unique."),
            Field::opt("size", "number[3]", "Overall [x, y, z] in metres, each 0.01..10000; largest / smallest at most 1000. Defaults: chair [0.45,0.9,0.5], table [1.6,0.75,0.9], stool [0.36,0.45,0.36], barrel [0.6,0.9,0.6], crate [0.6,0.6,0.6], house [6,h,5], fence [3,1,0.08], lamp_post [0.5,3,0.5], staircase [1,3,3.6], bridge [4,1.6,1.4], potion_bottle [0.1,0.18,0.1], sword [0.24,1,0.05], axe [0.3,0.75,0.05], shield [0.6,0.6,0.08], tree [3.4,4,3.4] (cone [2,4,2], palm [3,4,3]), rock [1,0.6,0.8], treasure_chest [0.8,0.55,0.5], lantern [0.2,0.36,0.2], boat [1.3,0.65,3.2], market_stall [2.2,2.3,1.7], well [1.6,2.2,1.5]."),
            Field::opt("center", "number[3]", "Where the base centre goes.").def("[0,0,0]"),
            Field::opt("rotate_deg", "number", "Turn about +Y, degrees.").def("0"),
            Field::opt("segments", "int", "barrel, table, stool, lamp_post, potion_bottle, sword, shield, well: steps around round parts (other kinds have none and reject it).").def("32").range(6.0, 128.0),
            Field::opt("seat_height", "number", "chair: seat top above the ground, 0.15..0.85 of the height. Default: half the height."),
            Field::opt("back", "bool", "chair: backrest; false makes a stool whose height is the seat.").def("true"),
            Field::opt("arms", "bool", "chair: armrests (needs back).").def("false"),
            Field::opt("shape", "string", "table, stool, shield, tree: outline (round is oval when the sizes differ; heater: a pointed shield; cone (or pine): a pine; palm: a palm). Defaults: table rect, stool round, shield round, tree round.").enums(&["rect", "round", "heater", "cone", "pine", "palm"]),
            Field::opt("apron", "bool", "table: rails under a rect top.").def("true"),
            Field::opt("hoops", "int", "barrel: metal hoops.").def("4").range(0.0, 8.0),
            Field::opt("bulge", "number", "barrel: middle radius / end radius - 1.").def("0.15").range(0.0, 0.5),
            Field::opt("braces", "bool", "crate: diagonal braces on the sides.").def("true"),
            Field::opt("floors", "int", "house: storeys (windows per floor).").def("1").range(1.0, 4.0),
            Field::opt("roof", "string", "house: roof style.").def("\"gable\"").enums(&["gable", "hip", "flat"]),
            Field::opt("door", "bool", "house: front (+Z) door.").def("true"),
            Field::opt("windows", "int", "house: windows per floor on the front and on the back.").def("2").range(0.0, 8.0),
            Field::opt("chimney", "bool", "house: chimney.").def("true"),
            Field::opt("panels", "int", "fence: panels between posts.").def("3").range(1.0, 32.0),
            Field::opt("pickets", "int", "fence: upright boards per panel (0: rails only).").def("4").range(0.0, 16.0),
            Field::opt("fill", "number", "potion_bottle: liquid level as a share of the body: 0 (empty) or 0.05..1.").def("0.7").range(0.0, 1.0),
            Field::opt("double", "bool", "axe: a blade on both sides.").def("false"),
            Field::opt("legs", "int", "stool: legs.").def("3").range(3.0, 6.0),
            Field::opt("rungs", "bool", "stool: rungs between the legs.").def("true"),
            Field::opt("steps", "int", "staircase: steps. Default: about 18 cm each.").range(2.0, 64.0),
            Field::opt("rails", "bool", "staircase, bridge: handrails on both sides (part of the height: staircase 0.9 m, at most 30%; bridge 0.9 m, at most 45%).").def("true"),
            Field::opt("arch", "number", "bridge: the deck's rise to the middle as a share of its height (0: flat).").def("0.4").range(0.0, 0.8),
            Field::opt("crowns", "int", "tree: leaf clusters (round, each but the top one on a branch) or tiers (cone); a palm has 3 + 2 crowns fronds.").def("4").range(1.0, 8.0),
            Field::opt("pieces", "int", "rock: stones (1: a boulder; more: a pile).").def("1").range(1.0, 6.0),
            Field::opt("seed", "int", "tree, rock, market_stall, well: picks the variation; the same seed always builds the same mesh.").def("0").range(0.0, 4294967295.0),
            Field::opt("open", "number", "treasure_chest: degrees the lid is turned open (size is the closed chest's).").def("0").range(0.0, 110.0),
            Field::opt("textures", "bool", "Textured materials (small images named asset_*, shared by every asset of the session); false: flat colours.").def("true"),
            Field::opt("far", "bool", "The version for a distance: same outline, size and colours from about a quarter of the triangles; small parts, and a material only they have, left out. Not for potion_bottle, sword, boat and trees but the palm: decimate those.").def("false"),
        ],
        example: r#"{"op":"asset","kind":"house","size":[6,5.5,5],"windows":2}"#,
    },
    OpSpec {
        op: "vehicle",
        summary: "A ready-made vehicle, textured, standing on y = 0 and facing +z, as five objects: body, wheel_front_left, wheel_front_right, wheel_rear_left, wheel_rear_right. Left is +x. Each wheel is a child of the body with its origin at its hub: rotate it about x to roll, about y to steer (three.js: rotation.order = 'YXZ' for both). Materials: paint (its color is the vehicle's), glass, trim, lights. Body tags (new_tags; {\"tag\":\"glass\"}): body, roof, glass, window_trim, headlights, taillights, reflectors, grille, plates, mirrors, handles, wipers, aerial, exhaust, axles, wheel_wells, underside, roof_rack, spoiler, spare_wheel; wheel tags: tyre, rim, brake.",
        fields: &[
            Field::opt("style", "string", "Which vehicle.").def("\"car\"").enums(&["car"]),
            Field::opt("name", "string", "Put before the objects' names: \"taxi\" gives taxi_body, taxi_wheel_front_left. Default: plain names."),
            Field::opt("color", "string | number[3]", "Paint: red, blue, white, green, orange, silver, yellow, teal, black, grey, brown, purple, pink, gold, beige, \"#rrggbb\", or linear [r,g,b] 0..1. Default: picked by seed (0: red)."),
            Field::opt("length", "number", "Bumper to bumper in metres; width and height follow. Defaults: car 4.6.").range(0.05, 100.0),
            Field::opt("center", "number[3]", "Where the middle of its place on the ground goes (within 500 lengths).").def("[0,0,0]"),
            Field::opt("wheel_size", "number", "Wheel radius, a factor.").def("1").range(0.75, 1.35),
            Field::opt("cabin_height", "number", "Height of the cabin above the doors' top, a factor.").def("1").range(0.7, 1.4),
            Field::opt("ride_height", "number", "Room under the body, a factor; wheel_size below 0.92 stops it at up to 0.82 (warned).").def("1").range(0.7, 2.5),
            Field::opt("seed", "int", "Picks the wheel design and the default colour.").def("0").range(0.0, 4294967295.0),
            Field::opt("roof_rack", "bool", "Rails and bars on the roof.").def("false"),
            Field::opt("spoiler", "bool", "A rear wing.").def("false"),
            Field::opt("spare_wheel", "bool", "A fifth wheel, on the roof.").def("false"),
            Field::opt("far", "bool", "The version to show far away: a quarter of the triangles, same places and materials.").def("false"),
        ],
        example: r#"{"op":"vehicle","style":"car","color":"blue","roof_rack":true}"#,
    },
    OpSpec {
        op: "garment",
        summary: "A garment sewn from a pattern, as a new object ready for cloth_simulate. tshirt: crew-neck T-shirt (front, back, set-in sleeves; corner UVs in pattern metres) placed on form (default: the built-in dress form with arms); tags front, back, sleeves, shoulders (pin those); reply garment {vertices, triangles, pins, spacing, p95_strain, max_strain, panels}. cap: a baseball cap crown (drafted, or your pattern) settled on a head form, Y up, front +Z, band at y 0; tags front, crown, band (pin it), panel:<name>; reply garment.edges, garment.cap. dress_form: the built-in torso form (y 0.9..1.52, facing +Z) with arm stubs (arms false: without).",
        fields: &[
            Field::req("kind", "string", "What to make.").enums(&["tshirt", "cap", "dress_form"]),
            Field::opt("name", "string", "Object name. Default: the kind, made unique."),
            Field::opt("arms", "bool", "dress_form: short arm stubs sloping 25 degrees down (separate closed shells with their roots in the torso; list it in cloth_simulate union_colliders to collide with their union; a tshirt's sleeves hang on them).").def("true"),
            Field::opt("form", "string", "tshirt: the object to fit around (closed, Y up, facing +Z, centred on the Y axis). Default: the built-in dress form with arms. Its pieces (vertices at the same position welded; at most 64) all collide: the biggest (bounding box) is the torso; a piece is an arm when it has 16+ vertices, is 6 cm+ across, sits 5 cm+ off the centre line, points more sideways than down, and starts within 6 cm of the torso at armhole height; each sleeve follows its side's arm (axis within 20 degrees up, 45 down, 45 forward or back), else hangs 40 degrees down. Two arms on one side are refused."),
            Field::opt("target_vertices", "int", "tshirt, cap: about this many vertices (lands within a few %). Default tshirt 6000, cap 3000 (cap: at most 50000).").range(500.0, 200000.0),
            Field::opt("chest", "number", "tshirt: chest circumference, m.").def("1.04").range(0.4, 2.5),
            Field::opt("length", "number", "tshirt: shoulder beside the neck to the hem.").def("0.54").range(0.2, 1.5),
            Field::opt("sleeve_length", "number", "tshirt: top of the sleeve cap to the cuff.").def("0.17").range(0.04, 0.9),
            Field::opt("cuff", "number", "tshirt: sleeve opening circumference.").def("0.32").range(0.12, 1.0),
            Field::opt("neck_width", "number", "tshirt: neck opening between the shoulder seams.").def("0.17").range(0.06, 0.4),
            Field::opt("neck_depth", "number", "tshirt: front neckline depth below the shoulder line.").def("0.075").range(0.005, 0.3),
            Field::opt("back_neck_depth", "number", "tshirt: back neckline depth.").def("0.02").range(0.005, 0.15),
            Field::opt("shoulder_width", "number", "tshirt: shoulder point to shoulder point, straight.").def("0.38").range(0.15, 1.0),
            Field::opt("shoulder_drop", "number", "tshirt: how far the shoulder seam falls to the shoulder point.").def("0.045").range(0.0, 0.15),
            Field::opt("armhole_depth", "number", "tshirt: shoulder line to underarm.").def("0.22").range(0.08, 0.6),
            Field::opt("cap_height", "number", "tshirt: sleeve cap height.").def("0.08").range(0.02, 0.25),
            Field::opt("fit", "string", "tshirt: waist shaping: boxy (straight side seams), regular (side seams up to 1.5 cm in at the form's narrowest section, 15 cm+ under the underarm) or slim (up to 3 cm); less where the form leaves no room or the shirt is short (garment.waist_inset says how far, with a warning when less than asked).").def("\"boxy\"").enums(&["boxy", "regular", "slim"]),
            Field::opt("circumference", "number", "cap: head circumference, the band's length, m.").def("0.58").range(0.3, 1.0),
            Field::opt("crown_height", "number", "cap: band straight up to the crown point (0.3..2.5 x the band's radius); 0.095 when structured is false.").def("0.115").range(0.03, 0.3),
            Field::opt("panel_count", "int", "cap: crown panels (6: two front panels with a centre seam; 5: one front panel with a top dart).").def("6").range(5.0, 6.0),
            Field::opt("seam_allowance", "number", "cap: allowance outside the seam line in the cutting lines (the mesh is the seam line).").def("0.01").range(0.0, 0.03),
            Field::opt("structured", "bool", "cap: front panels stiffened (buckram-backed) and blocked to stand off the forehead; false: soft, the crown lies on the head.").def("true"),
            Field::opt("pattern", "sewing_pattern", "cap: your own crown pattern instead of the drafted one (seam lines, metres). Edges not in a seam must form one loop, the band, unless the pattern's band names the band's edges (one loop or one chain; the other unsewn edges are free, an opening). Not with panel_count, circumference or crown_height."),
            Field::opt("band_shape", "band_shape", "cap: the band's shape, {oval: [half_x, half_z]} or {curve: [[x, z], ...]}, round when left out: scaled to the band's length, and the head form, the hat block and the placement follow it (an oval head: half axes about 0.095 sideways and 0.110 front to back for a 0.645 m band). The reply's garment.cap.band_scale says how it was scaled."),
            Field::opt("strict_seams", "bool", "cap: refuse a pattern whose seams' two edges differ in length by more than 1 % (false: sew them, the difference eased in, and warn naming the seam and both lengths).").def("false"),
        ],
        example: r#"{"op":"garment","kind":"tshirt","target_vertices":3000}"#,
    },
    OpSpec {
        op: "create_text",
        summary: "Adds 3D text: the string extruded along Z into closed, manifold solids (front faces +Z, reading along +X, Y up), in the built-in blocky font (A-Z a-z 0-9 . , ! ? - + = : ; ' \" / ( ) _) or a font from load_font, with an optional round or chamfered bevel. Faces are tagged front, back, side and bevel (select with {\"tag\":\"front\"}). Returns text {glyphs, lines, width, height, drawn (only when it differs from the text without spaces), missing, font, bevel, bevel_reduced}; with per_glyph the object names are in created_objects only.",
        fields: &[
            Field::req("text", "string", "The text; \\n starts a new line. Missing characters are left out with a warning. At most 10000 characters."),
            Field::opt("name", "string", "Object name (must be new); with per_glyph the objects are name/0, name/1, ... in the order of the drawn characters (text.drawn, or the text without spaces). Default: text, made unique."),
            Field::opt("size", "number", "Height of a capital letter (cap height). A line is 11/7 x size from baseline to baseline.").def("1").range(0.0001, 10000.0),
            Field::opt("depth", "number", "Extrusion depth along Z; the text spans z = -depth/2 .. depth/2.").def("0.2").range(0.0001, 10000.0),
            Field::opt("align", "string", "Each line about x = 0: left (starts at 0), center, right (ends at 0).").def("\"center\"").enums(&["left", "center", "right"]),
            Field::opt("valign", "string", "The block about y = 0: baseline (first baseline at 0), top (first cap top), center (first cap top to last baseline, centred), bottom (last baseline).").def("\"center\"").enums(&["baseline", "top", "center", "bottom"]),
            Field::opt("letter_spacing", "number", "Extra space between letters as a fraction of size; negative tightens (below -1/7 letters can touch).").def("0").range(-1.0, 10.0),
            Field::opt("line_spacing", "number", "Baseline distance as a multiple of the font's line height.").def("1").positive(),
            Field::opt("per_glyph", "bool", "One object per glyph (name/0, name/1, ...) instead of one object.").def("false"),
            Field::opt("center", "number[3]", "Moves the text here after layout.").def("[0,0,0]"),
            Field::opt("font", "string", "builtin, or the name given to load_font.").def("\"builtin\""),
            Field::opt("bevel", "number", "Bevel width on the front and back edges (0 = sharp); at most 0.45 x depth, narrowed per glyph where strokes are too thin (text.bevel_reduced). Bevel faces are tagged bevel.").def("0").at_least(0.0),
            Field::opt("bevel_segments", "int", "Rings across the bevel: 1 = flat chamfer, more = rounder.").def("2").range(1.0, 16.0),
            Field::opt("curve_segments", "int", "Straight pieces per curve of a loaded font's outlines.").def("8").range(1.0, 64.0),
            Field::opt("curve", "string", "Set the text along this curve object (first spline): letters keep their shape and stand to the left of the curve's direction, front towards its up (+Z for a curve in the XY plane); align puts each line at the curve's start, middle or end; valign defaults to baseline."),
            Field::opt("curve_offset", "number", "With curve: move the text on along it (default 0)."),
        ],
        example: r#"{"op":"create_text","text":"OPEN","name":"sign","size":0.5,"depth":0.1}"#,
    },
    OpSpec {
        op: "curve_create",
        summary: "Adds a curve object made of bezier, poly and nurbs splines. It has no faces and is not exported: curve_to_mesh makes a mesh of it, a curve_deform modifier lays a mesh along it (and follows curve_edit live), create_text sets text on it. Returns curve {length, splines}.",
        fields: &[
            Field::req("splines", "spline[]", "The splines, each {points, type?, cyclic?, handles?, left?, right?, tilt_deg?, radius?, weights?, order?, endpoint?, resolution?}."),
            Field::opt("name", "string", "Object name (must be new). Default: curve, made unique."),
            Field::opt("resolution", "int", "Segments per span of bezier and nurbs splines without their own.").def("12").range(1.0, 1024.0),
            Field::opt("flat", "bool", "A 2D curve in the XY plane (z is ignored): curve_to_mesh fills its closed splines, loops inside loops are holes.").def("false"),
            Field::opt("twist", "string", "How its frame turns: minimum (least turning), z_up or y_up (up stays towards that axis: roads, ribbons).").def("\"minimum\"").enums(&["minimum", "z_up", "y_up"]),
        ],
        example: r#"{"op":"curve_create","name":"path","splines":[{"points":[[0,0,0],[1,1,0],[2,0,0.5]],"radius":[1,0.6,0.2]}]}"#,
    },
    OpSpec {
        op: "curve_edit",
        summary: "Changes a curve object in place: points, whole splines, or settings. Modifiers that follow the curve update. Returns curve {length, splines}.",
        fields: &[
            Field::req("object", "string", "Curve object."),
            Field::opt("splines", "spline[]", "Replaces every spline (as in curve_create)."),
            Field::opt("spline", "int", "The spline that points and the settings below apply to. Default: points on spline 0, settings on every spline."),
            Field::opt("points", "curve_point[]", "Point changes, each {index, position | offset, left?, right?, handles?, handles_right?, tilt_deg?, radius?, weight?}."),
            Field::opt("cyclic", "bool", "Join the end to the start."),
            Field::opt("order", "int", "nurbs: degree + 1.").range(2.0, 6.0),
            Field::opt("endpoint", "bool", "nurbs: start and end at the end points."),
            Field::opt("resolution", "int", "Segments per span.").range(1.0, 1024.0),
            Field::opt("flat", "bool", "Make it 2D, or 3D again."),
            Field::opt("twist", "string", "minimum, z_up or y_up.").enums(&["minimum", "z_up", "y_up"]),
            Field::opt("translate", "number[3]", "Move every point, after the other changes."),
        ],
        example: r#"{"op":"curve_edit","object":"path","points":[{"index":1,"offset":[0,0.5,0]}]}"#,
    },
    OpSpec {
        op: "curve_to_mesh",
        summary: "Adds a mesh made of a curve object: bevel_depth makes a round tube, extrude a ribbon, both a rounded slab, profile any cross-section; point radius, tilt and taper apply along it. Closed splines of a flat curve become filled plates (inner loops are holes), extruded along Z and bevelled outwards. Closed sections with caps give closed solids; a scale of 0 makes a tip. UVs run along the length. Faces are tagged side, cap, cap_start, cap_end, front, back, bevel. The curve stays; run it again after an edit.",
        fields: &[
            Field::req("object", "string", "Curve object."),
            Field::opt("name", "string", "Name of the mesh (must be new). Default: <object>_mesh, made unique."),
            Field::opt("bevel_depth", "number", "Radius of the round bevel.").def("0").range(0.0, 1e9),
            Field::opt("bevel_resolution", "int", "Roundness: a tube has 2 x (bevel_resolution + 2) sides.").def("4").range(0.0, 64.0),
            Field::opt("extrude", "number", "Half height along the curve's up (a filled plate is 2 x extrude thick).").def("0").range(0.0, 1e9),
            Field::opt("offset", "number", "Filled plates: move the outline outwards (negative: inwards).").range(-1e9, 1e9),
            Field::opt("profile", "number[2][]", "Closed cross-section [[right, up], ...] as seen looking along the curve, instead of bevel_depth and extrude."),
            Field::opt("profile_object", "string", "A curve object as cross-section (x right, y up); its open splines make open strips."),
            Field::opt("taper", "string", "A curve object whose height y, over its x extent, scales the section along the curve's length."),
            Field::opt("taper_mode", "string", "The taper replaces, multiplies or adds to the point radii.").def("\"override\"").enums(&["override", "multiply", "add"]),
            Field::opt("caps", "bool", "Close the ends of open splines.").def("true"),
            Field::opt("fill", "string", "Flat curves: sides to fill, both, front (+Z), back, or none (sweep closed splines instead). Default both.").enums(&["both", "front", "back", "none"]),
        ],
        example: r#"{"op":"curve_to_mesh","object":"path","name":"horn","bevel_depth":0.1}"#,
    },
    OpSpec {
        op: "load_font",
        summary: "Loads a TrueType font (.ttf, or .otf with TrueType outlines; CFF outlines are refused) for create_text's font field. Fonts stay in the session (no undo step); at most 8 fonts of at most 32 MB each. Returns font {name, family, glyphs, units_per_em, cap_height_em, bytes, loaded}.",
        fields: &[
            Field::opt("name", "string", "Name for create_text's font (not builtin); loading the same name again replaces it.").def("\"font\""),
            Field::opt("data", "base64", "The font file's bytes. Required unless path is given to the CLI."),
            Field::opt("path", "string", "Font file path: the meshforge CLI reads it and sends data; the library and wasm refuse it (a server must never read a client's path)."),
        ],
        example: r#"{"op":"load_font","name":"sign","path":"fonts/MyFont.ttf"}"#,
    },
    OpSpec {
        op: "load_image",
        summary: "Loads a texture image (PNG, JPEG, WebP or KTX2; the bytes are kept as they are, never re-encoded) for set_material's texture maps, or names an external image URI that export_glb refers to. Images stay in the session (no undo step); at most 256 images, 64 MB each, 512 MB in all. Returns image {name, mime, width, height, bytes, uri?, loaded}.",
        fields: &[
            Field::opt("name", "string", "Name the texture maps use; loading the same name again replaces that image. Default: image, made unique.").def("\"image\""),
            Field::opt("data", "base64", "The image file's bytes. Required unless path or uri is given."),
            Field::opt("path", "string", "Image file path: the meshforge CLI reads it and sends data; the library and wasm refuse it."),
            Field::opt("uri", "string", "External image URI (.png, .jpg, .webp, .ktx2) written into the glTF as is; nothing is embedded."),
        ],
        example: r#"{"op":"load_image","name":"wood","path":"textures/wood.png"}"#,
    },
    OpSpec {
        op: "generate_texture",
        summary: "Generates procedural PBR textures, seeded, deterministic and seamless, from a preset (wood, stone, brick, metal, fabric, grass, dirt, rust, tiles, marble, bark, leather, ...) or a recipe (named fields of noise / voronoi / wave / gradient / brick / checker layers with blend modes, colour ramps, height -> normal / ambient occlusion / edge wear). Stores PNG images <name>_base_color, <name>_normal (when the recipe has a normal map) and <name>_orm (R occlusion, G roughness, B metallic) like load_image (no undo step; reusing a name replaces them). With object, also creates or updates a material using them (factors 1) and assigns it like set_material; the object needs UVs (uv0). With projection triplanar the maps are baked onto the object's uv0 layout instead (pattern placed by the surface: scale world units per tile). Returns texture {width, height, seed, tileable, projection, uv_coverage?, images [{name, map, bytes}], ms} (+ material and assigned_faces with object).",
        fields: &[
            Field::opt("name", "string", "Image name prefix (1..=64 bytes). Default: the preset name, or texture."),
            Field::opt("preset", "string", "Built-in recipe: wood (planks), wood_grain (one board), stone, rock, brick, masonry, metal, iron, fabric, leather, grass, dirt, bark, leaves, rust, tiles, roof_tiles, marble, plaster or glass. Give preset or recipe."),
            Field::opt("recipe", "recipe", "A recipe: {size?, seed?, tileable?, fields: [{name, layers: [{pattern: {type, ...}, levels?, power?, ramp?, invert?, blend?, opacity?, mask?}]}], base_color?: [{field + ramp, or color; blend?, opacity?, mask?}], roughness?, metallic?: {value} or {field, ramp?}, height?: {field, depth?}, normal?: {strength?}, ao?: {radius?, strength?, directions?, steps?}, wear?: {amount?, radius?, color?, roughness?, metallic?, mask?}}. Pattern types: noise, voronoi, wave, gradient, brick, checker, field, constant (see docs/command-api.md)."),
            Field::opt("size", "int", "Texture side in texels. Default: the recipe's (presets: 1024, the small ones for props 128 to 512).").range(1.0, 4096.0),
            Field::opt("seed", "int", "Seed; same seed, same texels. Default: the recipe's.").range(0.0, 4294967295.0),
            Field::opt("tileable", "bool", "Seamless tiling. Default: the recipe's (presets: true)."),
            Field::opt("object", "string", "Object to give a material using the textures."),
            Field::opt("material", "string", "Material name (needs object). Default: name."),
            Field::opt("uv_scale", "number[2]", "UV scale of the texture slots: [4,4] repeats the tile 4 times across the UVs (needs object)."),
            Field::opt("target", "string", "object (every face) or selection (needs object).")
                .def("\"object\"")
                .enums(&["selection", "object"]),
            Field::opt("faces", "int[]", "Assign to these faces only (needs object)."),
            Field::opt("projection", "string", "tile: a seamless tile repeated over the UVs; triplanar: baked onto the object's own uv0 layout from its surface (no seams or stretching across UV islands; needs object).")
                .def("\"tile\"")
                .enums(&["tile", "triplanar"]),
            Field::opt("scale", "number", "Triplanar: world units per tile of the pattern. Default 1.").range(1e-6, 1e6),
            Field::opt("sharpness", "number", "Triplanar: blend sharpness between the three axis projections. Default 4.").range(0.0, 64.0),
        ],
        example: r#"{"op":"generate_texture","preset":"wood","size":1024,"seed":3,"object":"box","uv_scale":[2,2]}"#,
    },
    OpSpec {
        op: "bake_ao",
        summary: "Bakes ambient occlusion of an object into a session image (PNG, 1 = open, 0 = occluded) over one of its UV sets: cosine-weighted rays from every texel, blocked by the object and the occluders within distance; deterministic for a seed. Use the image as set_material's occlusion map. Not an undo step; the object does not change. Returns image {name, mime, width, height, bytes, loaded} and bake {map, width, height, samples, baked_texels, margin_texels, coverage, mean, occluder_triangles}.",
        fields: &[
            OBJECT,
            Field::opt("image", "string", "Image name to store; an image of that name is replaced. Default: <object>_ao."),
            Field::opt("size", "int", "Square image size in texels.").def("1024").range(1.0, 16384.0),
            Field::opt("width", "int", "Image width (overrides size).").range(1.0, 16384.0),
            Field::opt("height", "int", "Image height (overrides size).").range(1.0, 16384.0),
            Field::opt("samples", "int", "Rays per texel; width x height x samples at most 2^34.").def("64").range(1.0, 65536.0),
            Field::opt("distance", "number", "Occlusion distance in scene units: farther hits do not darken.").def("1"),
            Field::opt("denoise", "int", "Edge-aware denoise passes (0 = off): smooths sampling noise but keeps creases, contact edges and UV islands apart; deterministic. 2-4 bring a low-sample bake closer to a converged one. Restores the brightness the filter drops, per channel, locally (within its reach of 2^passes texels) and by at most 2x, so sparse bright fireflies on a near-black background still lose most of their energy (up to ~96%); on the bench the mean stays within 0.1%.").def("0").range(0.0, 8.0),
            Field::opt("seed", "int", "Sampling seed; the same seed gives the same image.").def("0"),
            Field::opt("margin", "int", "Edge padding in texels around UV islands (so mipmaps do not bleed).").def("16").range(0.0, 1024.0),
            Field::opt("uv", "int", "UV set to bake into (0 = uv0).").def("0").range(0.0, 7.0),
            Field::opt("normals", "string", "Shading normals: mesh (the object's own, as export shows it), smooth or flat.").def("\"mesh\"").enums(&["mesh", "smooth", "flat"]),
            Field::opt("occluders", "string[]", "Objects casting occlusion besides the object. Default: every other object; [] for the object alone."),
            Field::opt("bit_depth", "int", "PNG bits per channel: 8 or 16 (other values are refused).").def("8").range(8.0, 16.0),
            Field::opt("apply_modifiers", "bool", "Bake the meshes with their modifier stacks evaluated.").def("true"),
        ],
        example: r#"{"op":"bake_ao","object":"crate","size":1024,"samples":64,"distance":0.5}"#,
    },
    OpSpec {
        op: "bake_normal",
        summary: "Bakes a normal map from detailed source objects onto an object's UV set (the high-to-low bake): from each texel a ray starts extrusion outside the object and runs inward along its normal; the first source surface hit gives the normal stored (MikkTSpace tangent space as glTF reads it, green up; or object space). Optionally also a 16-bit height map (signed distance to the source, 0.5 = on the surface). Use the image as set_material's normal_texture. Not an undo step; the objects do not change. Returns image {...} and bake {map, width, height, samples, baked_texels, margin_texels, coverage, occluder_triangles, misses, height_image?, height_range?}.",
        fields: &[
            OBJECT,
            Field::req("source", "string[]", "Detailed objects to take the normals from (not the object itself)."),
            Field::opt("image", "string", "Image name to store; an image of that name is replaced. Default: <object>_normal."),
            Field::opt("size", "int", "Square image size in texels.").def("1024").range(1.0, 16384.0),
            Field::opt("width", "int", "Image width (overrides size).").range(1.0, 16384.0),
            Field::opt("height", "int", "Image height (overrides size).").range(1.0, 16384.0),
            Field::opt("space", "string", "tangent (glTF normal map) or object.").def("\"tangent\"").enums(&["tangent", "object"]),
            Field::opt("extrusion", "number", "Cage extrusion in scene units: rays start this far outside the object. Default: 1% of its bounding-box diagonal."),
            Field::opt("max_distance", "number", "Longest ray from the cage, scene units; 0 = unlimited.").def("0"),
            Field::opt("samples", "int", "Samples per texel spread over its footprint (anti-aliasing); 1 = the texel centre.").def("1").range(1.0, 256.0),
            Field::opt("seed", "int", "Jitter seed.").def("0"),
            Field::opt("margin", "int", "Edge padding in texels around UV islands.").def("16").range(0.0, 1024.0),
            Field::opt("uv", "int", "UV set to bake into (0 = uv0).").def("0").range(0.0, 7.0),
            Field::opt("normals", "string", "The object's shading normals: mesh, smooth or flat.").def("\"mesh\"").enums(&["mesh", "smooth", "flat"]),
            Field::opt("height_image", "string", "Also store a 16-bit height map under this name."),
            Field::opt("height_range", "number", "Height (scene units) that maps to 0 and 1 in the height map. Default: the largest height found."),
            Field::opt("bit_depth", "int", "Normal map PNG bits per channel: 8 or 16 (other values are refused).").def("8").range(8.0, 16.0),
            Field::opt("apply_modifiers", "bool", "Bake the meshes with their modifier stacks evaluated.").def("true"),
        ],
        example: r#"{"op":"bake_normal","object":"rock_low","source":["rock_high"],"size":2048,"extrusion":0.05}"#,
    },
    OpSpec {
        op: "bake_curvature",
        summary: "Bakes a curvature map into an object's UV set: the mesh's mean curvature per vertex (cotangent Laplacian), interpolated. signed: 0.5 = flat, lighter = convex (edges, bumps), darker = concave (crevices), like Blender's Pointiness; convexity / cavity keep one side (black elsewhere). Good for edge wear and dirt masks. Not an undo step. Returns image {...} and bake {map, width, height, samples, baked_texels, margin_texels, coverage, occluder_triangles, scale}.",
        fields: &[
            OBJECT,
            Field::opt("image", "string", "Image name to store; an image of that name is replaced. Default: <object>_curvature."),
            Field::opt("size", "int", "Square image size in texels.").def("1024").range(1.0, 16384.0),
            Field::opt("width", "int", "Image width (overrides size).").range(1.0, 16384.0),
            Field::opt("height", "int", "Image height (overrides size).").range(1.0, 16384.0),
            Field::opt("mode", "string", "signed, convexity or cavity.").def("\"signed\"").enums(&["signed", "convexity", "cavity"]),
            Field::opt("scale", "number", "Texel value per unit of curvature (1 / scene units); 0 = automatic (the 99th percentile maps to the full range; the result reports it).").def("0"),
            Field::opt("margin", "int", "Edge padding in texels around UV islands.").def("16").range(0.0, 1024.0),
            Field::opt("uv", "int", "UV set to bake into (0 = uv0).").def("0").range(0.0, 7.0),
            Field::opt("bit_depth", "int", "PNG bits per channel: 8 or 16 (other values are refused).").def("8").range(8.0, 16.0),
            Field::opt("apply_modifiers", "bool", "Bake the mesh with its modifier stack evaluated.").def("true"),
        ],
        example: r#"{"op":"bake_curvature","object":"crate","size":1024,"mode":"convexity"}"#,
    },
    OpSpec {
        op: "bake_thickness",
        summary: "Bakes a thickness map into an object's UV set: from each texel, cosine-weighted rays go into the object and the mean distance to the far side (capped at distance) over distance is stored: 1 = at least distance thick, towards 0 = thin (ears, leaves, cloth edges). For subsurface or translucency masks. Not an undo step. Returns image {...} and bake {map, width, height, samples, baked_texels, margin_texels, coverage, mean, occluder_triangles}.",
        fields: &[
            OBJECT,
            Field::opt("image", "string", "Image name to store; an image of that name is replaced. Default: <object>_thickness."),
            Field::opt("size", "int", "Square image size in texels.").def("1024").range(1.0, 16384.0),
            Field::opt("width", "int", "Image width (overrides size).").range(1.0, 16384.0),
            Field::opt("height", "int", "Image height (overrides size).").range(1.0, 16384.0),
            Field::opt("samples", "int", "Rays per texel; width x height x samples at most 2^34.").def("64").range(1.0, 65536.0),
            Field::opt("distance", "number", "Thickness (scene units) that reads as 1.").def("1"),
            Field::opt("seed", "int", "Sampling seed; the same seed gives the same image.").def("0"),
            Field::opt("normals", "string", "Shading normals: mesh, smooth or flat.").def("\"mesh\"").enums(&["mesh", "smooth", "flat"]),
            Field::opt("margin", "int", "Edge padding in texels around UV islands.").def("16").range(0.0, 1024.0),
            Field::opt("uv", "int", "UV set to bake into (0 = uv0).").def("0").range(0.0, 7.0),
            Field::opt("bit_depth", "int", "PNG bits per channel: 8 or 16 (other values are refused).").def("8").range(8.0, 16.0),
            Field::opt("apply_modifiers", "bool", "Bake the mesh with its modifier stack evaluated.").def("true"),
        ],
        example: r#"{"op":"bake_thickness","object":"leaf","size":512,"samples":32,"distance":0.05}"#,
    },
    OpSpec {
        op: "bake_lightmap",
        summary: "Bakes lightmaps for a scene: the diffuse lighting (direct + indirect bounces) every object receives, as irradiance / π in linear RGB without the surface's own colour (multiply by the base colour at render time; Blender's Diffuse bake with Color off), into each baked object's lightmap UV set (uv1 from uv_lightmap). Every object casts shadows and bounces light in its material colour (0.8 grey without one); emissive materials light too. Images <object>_lightmap (16-bit PNG by default). Not an undo step. Returns lightmap {images, objects, size, samples, bounces, scene_triangles, max_value}.",
        fields: &[
            Field::opt("objects", "string[]", "Objects to bake. Default: all (each needs the UV set)."),
            Field::opt("lights", "light[]", "Suns {type:sun, direction, strength (W/m², default 1), color} and point lights {type:point, position, power (W, default 100), color}; Blender's units. At most 64."),
            Field::opt("size", "int", "Lightmap size per object, texels (square).").def("512").range(1.0, 16384.0),
            Field::opt("samples", "int", "Samples per texel: points over the texel, each with direct light and one indirect path.").def("64").range(1.0, 65536.0),
            Field::opt("bounces", "int", "Diffuse bounces; 0 = direct light only.").def("3").range(0.0, 16.0),
            Field::opt("denoise", "int", "Edge-aware denoise passes (0 = off): smooths sampling noise but keeps creases and UV islands apart; deterministic. Restores the brightness the filter drops, per channel, locally (within its reach of 2^passes texels) and by at most 2x, so sparse bright fireflies on a near-black background still lose most of their energy (up to ~96%); on the bench room the mean stays within 0.1% at 4-32 samples.").def("0").range(0.0, 8.0),
            Field::opt("seed", "int", "Sampling seed; the same seed gives the same images.").def("0"),
            Field::opt("margin", "int", "Edge padding in texels around UV islands.").def("4").range(0.0, 1024.0),
            Field::opt("uv", "int", "Lightmap UV set (1 = uv1, what uv_lightmap writes).").def("1").range(0.0, 7.0),
            Field::opt("exposure", "number", "Scale applied before writing the PNG (values above 1 clip; the result's max_value tells the brightest texel).").def("1"),
            Field::opt("bit_depth", "int", "PNG bits per channel: 16 or 8 (other values are refused).").def("16").range(8.0, 16.0),
            Field::opt("apply_modifiers", "bool", "Use the meshes with their modifier stacks evaluated.").def("true"),
        ],
        example: r#"{"op":"bake_lightmap","lights":[{"type":"sun","direction":[0.3,0.5,-1],"strength":3}],"size":512,"samples":64,"bounces":3}"#,
    },
    OpSpec {
        op: "paint_vertex_colors",
        summary: "Paints vertex colours (linear RGBA per face corner; exported as glTF COLOR_0): a solid color or a gradient, on every face, the selection (faces or vertices), given faces, or the corners around given vertices. remove clears them. Returns painted_corners.",
        fields: &[
            OBJECT,
            Field::opt("color", "number[3|4]", "Linear [r,g,b] or [r,g,b,a], each 0..=1.").range(0.0, 1.0),
            Field::opt("gradient", "object", "A gradient instead of color: {colors: 2..16 colours, kind?: linear (from -> to) or radial (center, radius)}.").children(&[
                Field::opt("colors", "number[3|4][]", "Colour stops, spread evenly (2 to 16; required).").range(0.0, 1.0),
                Field::opt("kind", "string", "linear or radial.").def("\"linear\"").enums(&["linear", "radial"]),
                Field::opt("from", "number[3]", "linear: where the first colour sits."),
                Field::opt("to", "number[3]", "linear: where the last colour sits."),
                Field::opt("center", "number[3]", "radial: the centre (first colour)."),
                Field::opt("radius", "number", "radial: distance of the last colour.").positive(),
            ]),
            Field::opt("target", "string", "object (every face) or selection (the faces or vertices selected).")
                .def("\"object\"")
                .enums(&["selection", "object"]),
            Field::opt("faces", "int[]", "Paint these faces only."),
            Field::opt("vertices", "int[]", "Paint the corners around these vertices only."),
            Field::opt("remove", "bool", "Remove the object's vertex colours instead.").def("false"),
        ],
        example: r#"{"op":"paint_vertex_colors","object":"leaves","gradient":{"colors":[[0.25,0.15,0.05],[0.2,0.6,0.15]],"from":[0,0,0],"to":[0,3,0]}}"#,
    },
    OpSpec {
        op: "create_skeleton",
        summary: "Adds a named skeleton from joints {name, parent?, head, tail?}, parents first; binds have no rotation. A joint without children that has a tail gets a <name>_end tip joint there (tips take no weight). Use it with auto_weights. Returns skeleton {name, joints, tips}.",
        fields: &[
            Field::req("name", "string", "Skeleton name (must be new)."),
            Field::req("joints", "joint[]", "Joints in order, parents before children: name (unique), parent (an earlier joint's name; omit for a root), head [x,y,z] (the joint), tail [x,y,z] (where a joint without children ends)."),
        ],
        example: r#"{"op":"create_skeleton","name":"arm_rig","joints":[{"name":"upper","head":[0,0,0]},{"name":"lower","parent":"upper","head":[0,1,0],"tail":[0,2,0]}]}"#,
    },
    OpSpec {
        op: "auto_weights",
        summary: "Automatic skin weights (bone heat) for objects, solved together, against a skeleton: one in the session (import_gltf of a rigged .glb, create_skeleton) or inline joints (makes a new skeleton). Binds the objects to it; export_glb writes the skin. Replaces earlier weights. Returns skin {skeleton, objects, vertices, weighted, unweighted, max_influences, joints, joints_used} (detail per joint and object in full replies).",
        fields: &[
            Field::req("objects", "string[]", "Objects to weight together (a body and its parts)."),
            Field::opt("skeleton", "string", "Skeleton name; with joints, the new skeleton's name (default skeleton, made unique). Without joints it may be omitted when the session has exactly one skeleton."),
            Field::opt("joints", "joint[]", "Inline joints {name, parent?, head, tail?}, parents first: makes a new skeleton, as create_skeleton."),
            Field::opt("profile", "string", "default for plain skinning (each joint's weight kept near its bone); correctives_runtime for runtimes that apply pose-driven corrective shapes (the hlab passes, smoother finger roots); hlab for the pre-0.4 default (hip, clavicle and face passes, no reach cap).").def("\"default\"").enums(&["default", "correctives_runtime", "hlab"]),
            Field::opt("shoulder_style", "string", "heat, or correctives: a wider shoulder falloff for bodies that ship shoulder corrective shapes.").def("\"heat\"").enums(&["heat", "correctives"]),
        ],
        example: r#"{"op":"auto_weights","objects":["arm"],"skeleton":"arm_rig"}"#,
    },
    OpSpec {
        op: "transfer_weights",
        summary: "Copies skin weights from a skinned object (from) onto another object (a garment, a prop, an edited copy) by closest surface plus inpainting, and binds it to the same skeleton. Returns skin like auto_weights (detail adds matched and inpainted vertices).",
        fields: &[
            Field::req("object", "string", "The object to weight."),
            Field::req("from", "string", "The skinned source object."),
            Field::opt("exclude_joints", "string[]", "Joint name prefixes the result must not use (e.g. hair_)."),
        ],
        example: r#"{"op":"transfer_weights","object":"sleeve","from":"arm"}"#,
    },
    OpSpec {
        op: "shrinkwrap",
        summary: "Moves the object's vertices (all, or the faces select picks) onto target's surface plus offset along its normal, keeping topology: fits a garment or hair onto a body. Past an edge or corner of the target the offset follows the direction from the surface (the shell rounds creases). Returns fit {target, moved, max_displacement, flipped (faces turned over), flipped_faces, missed, degenerate (zero-area faces), self_intersections (face pairs the wrap made cross)}.",
        fields: &[
            Field::req("object", "string", "The object to wrap (a garment)."),
            Field::req("target", "string", "The surface to wrap onto (a body)."),
            Field::opt("offset", "number", "Distance kept from the target, along its normal (negative goes inside).").def("0"),
            Field::opt("select", "selector", "Wrap only these faces' (or vertices') vertices, e.g. {\"tag\":\"side\"}; default: the whole object (the current selection is not used)."),
            Field::opt("mode", "string", "nearest: the closest surface point; project: along each vertex's normal, either way (vertices whose line misses stay).")
                .def("\"nearest\"")
                .enums(&["nearest", "project"]),
            Field::opt("smooth", "int", "Relaxation passes after wrapping (each evens out bunched vertices, then re-wraps).").def("0").range(0.0, 100.0),
        ],
        example: r#"{"op":"shrinkwrap","object":"shirt","target":"body","offset":0.005,"smooth":2}"#,
    },
    OpSpec {
        op: "snap_to_surface",
        summary: "Moves the whole object so its anchor lands on the closest point of target's surface (plus offset along the normal); align_normal also turns it about the anchor so axis points along the normal. For placing parts: hair clumps, buttons, eyes. Returns snap {target, point, normal, translate, rotation_deg}.",
        fields: &[
            Field::req("object", "string", "The part to place."),
            Field::req("target", "string", "The surface to place it on."),
            Field::opt("anchor", "string | number[3]", "The object's point that lands on the surface: the centre of its bounding box's bottom (min_y), its centre, the world origin, or a point.")
                .def("\"min_y\"")
                .enums(&["min_y", "center", "origin"]),
            Field::opt("align_normal", "bool", "Also turn the object so axis points along the surface normal.").def("false"),
            Field::opt("axis", "string", "The object's axis align_normal turns onto the normal.")
                .def("\"y\"")
                .enums(&["x", "y", "z"]),
            Field::opt("offset", "number", "Distance from the surface along its normal.").def("0"),
        ],
        example: r#"{"op":"snap_to_surface","object":"clump3","target":"head","anchor":"min_y","align_normal":true}"#,
    },
    OpSpec {
        op: "check_poke_through",
        summary: "Reports where object (a garment) and against (a closed body) pass through each other, changing nothing: inside = garment vertices inside the body or closer than clearance (samples: the deepest, {vertex, position, depth}), crossings = garment/body triangle pairs that cross (crossing_points). clean when both are 0; complete:false when the crossing count hit its work cap. Reads the garment's own mesh (its cage, so sample vertex ids are its ids) against the body's evaluated mesh (modifiers applied).",
        fields: &[
            Field::req("object", "string", "The garment."),
            Field::req("against", "string", "The body (closed)."),
            Field::opt("clearance", "number", "Garment vertices closer than this to the body count too (use your shrinkwrap offset).").def("0").at_least(0.0),
            Field::opt("limit", "int", "Samples listed of each kind.").def("5").range(1.0, 64.0),
        ],
        example: r#"{"op":"check_poke_through","object":"shirt","against":"body","clearance":0.004}"#,
    },
    OpSpec {
        op: "place",
        summary: "Drops object (and with) along direction (default down) until it rests on on. contact full (default): its base reaches the lowest surface under its footprint, so no corner floats (a house on uneven terrain; higher ground goes into it); first: stops at the first touch (a deck across two banks, a lid). sink pushes it further in. Unlike snap_to_surface (one anchor to the closest point), place rests the whole footprint. Returns placement {on, moved, gap_closed, sink, contact_points, embed_max, missed, rotation_deg}.",
        fields: &[
            Field::req("object", "string", "The object to move."),
            Field::req("on", "string | string[]", "The surface(s) to rest on: terrain, a deck, [\"bank_l\",\"bank_r\"]."),
            Field::opt("at", "number[2]", "[x, z] for the centre of object's box before dropping (vertical direction only); default: where it is."),
            Field::opt("sink", "number", "How far to push it in past the contact (houses on terrain: a few cm; negative leaves a gap).").def("0"),
            Field::opt("align_normal", "bool", "Also tilt it so its up side follows the surface normal under its footprint.").def("false"),
            Field::opt("direction", "number[3]", "Direction to drop along.").def("[0,-1,0]"),
            Field::opt("contact", "string", "full: nothing of the footprint floats; first: the first touch (spans).")
                .def("\"full\"")
                .enums(&["full", "first"]),
            Field::opt("with", "string[]", "More objects moved the same way (rails on a deck)."),
        ],
        example: r#"{"op":"place","object":"house","on":"terrain","sink":0.03}"#,
    },
    OpSpec {
        op: "align",
        summary: "Moves object (and with) along axis so its box's mode side (min, center, max) lines up with to's target_mode side, plus offset: a lid's bottom on a box's top (mode min, target_mode max), a door centred on a wall. Returns placement {on, moved}.",
        fields: &[
            Field::req("object", "string", "The object to move."),
            Field::req("to", "string", "The object to line up with (does not move)."),
            Field::req("axis", "string", "The axis to move along.").enums(&["x", "y", "z"]),
            Field::opt("mode", "string", "object's box anchor.")
                .def("\"center\"")
                .enums(&["min", "center", "max"]),
            Field::opt("target_mode", "string", "to's box anchor; default: the same as mode.").enums(&["min", "center", "max"]),
            Field::opt("offset", "number", "Extra distance along the axis.").def("0"),
            Field::opt("with", "string[]", "More objects moved by the same amount."),
        ],
        example: r#"{"op":"align","object":"lid","to":"box","axis":"y","mode":"min","target_mode":"max"}"#,
    },
    OpSpec {
        op: "check_contacts",
        summary: "Read-only contact lint for the end of a build: pairs with near boxes are contact (within tolerance), intersecting (surfaces cross, or one inside the other) or gap (distance); objects not connected through contacts to the ground (the ground object, or the plane y = 0) float, listed with the gap to close, what is below and a fix command. require {\"floating\":0} fails with check_failed when more float. Returns contacts {objects, ground, tolerance, contact, intersecting, gap, floating [{object, gap, below, group, fix}], pairs (full replies: {a, b, kind, distance, support, spread})}. Containment needs a closed container.",
        fields: &[
            Field::opt("objects", "string | string[]", "\"*\" (every object) or object names.").def("\"*\""),
            Field::opt("ground", "string", "The ground object (terrain); default: the plane y = 0."),
            Field::opt("tolerance", "number", "Surfaces closer than this touch.").def("0.002").at_least(0.0),
            Field::opt("require", "object", "Most allowed; more fails with check_failed.").children(&[
                Field::opt("floating", "int", "Floating objects allowed (0: everything stands on something)."),
                Field::opt("intersecting", "int", "Intersecting pairs allowed (pairs with the ground do not count)."),
                Field::opt("min_support", "number", "Least spread (world units) a contact needs to hold a part up; a part on a single point or a sliver then floats. Intersecting pairs always hold.").at_least(0.0),
            ]),
            Field::opt("limit", "int", "Pairs listed (counts cover all).").def("64").range(1.0, 1024.0),
        ],
        example: r#"{"op":"check_contacts","ground":"terrain","require":{"floating":0}}"#,
    },
    OpSpec {
        op: "pose",
        summary: "Poses a skinned object to see it bend: rotations per joint, stored on the object (the bind mesh, its skin and what edits act on are unchanged). Preview shows the posed mesh (linear blend skinning) and query adds pose (posed bbox, volume, closed); export_glb writes the bind mesh and skin (pose_clip adds the pose as an animation). Returns pose {skeleton, rotations, bbox, bind_bbox, max_offset, volume, closed, objects}; bbox elsewhere (query, the objects summary) stays the bind pose.",
        fields: &[
            Field::opt("object", "string", "A skinned object (auto_weights, transfer_weights, or an imported rigged .glb). Required unless skeleton."),
            Field::opt("skeleton", "string", "Instead of object: pose every object bound to this skeleton (a body and its clothes) in one undo step."),
            Field::opt("rotations", "joint rotations", "Joint name -> [rx, ry, rz]: Euler angles applied about X, then Y, then Z, in the joint's own bind frame (create_skeleton joints: the world axes), about the joint, on top of its bind; children follow. Joints not named stay in bind pose. Required unless reset."),
            Field::opt("degrees", "bool", "Angles in degrees; false: radians.").def("true"),
            Field::opt("merge", "bool", "Keep the joints already posed and change only these (false: these rotations replace the whole pose).").def("false"),
            Field::opt("reset", "bool", "Back to the bind pose (alone, without rotations).").def("false"),
        ],
        example: r#"{"op":"pose","object":"arm","rotations":{"lower":[60,0,0]}}"#,
    },
    OpSpec {
        op: "weights_normalize",
        summary: "Scales each vertex's skin weights to sum to 1 (Blender's Normalize All). Locked joints keep their weight and the others share the rest; a vertex with nothing unlocked, or locked weights over 1, stays (skipped, warned). Returns weights {vertices, changed, removed, added, skipped, max_influences, unnormalized, unweighted}.",
        fields: &[
            Field::req("object", "string", "The skinned object."),
            Field::opt("lock", "string[]", "Joints whose weights stay as they are."),
            SELECT_FIELD,
        ],
        example: r#"{"op":"weights_normalize","object":"body"}"#,
    },
    OpSpec {
        op: "weights_limit",
        summary: "Keeps each vertex's limit largest influences (Blender's Limit Total; ties keep the lower joint index), then by default scales them to sum to 1. Returns weights like weights_normalize.",
        fields: &[
            Field::req("object", "string", "The skinned object."),
            Field::opt("limit", "int", "Influences kept per vertex (4: what glTF holds).").def("4").range(1.0, 8.0),
            Field::opt("normalize", "bool", "Scale each vertex's weights to sum to 1 afterwards.").def("true"),
            SELECT_FIELD,
        ],
        example: r#"{"op":"weights_limit","object":"body","limit":4}"#,
    },
    OpSpec {
        op: "weights_clean",
        summary: "Removes weights at or below threshold (Blender's Clean): every joint, or one group (a joint or a weight layer, whose values become 0). Vertices left with no weight are warned about. Returns weights like weights_normalize.",
        fields: &[
            Field::req("object", "string", "The object."),
            Field::req("threshold", "number", "Weights at or below this are removed.").range(0.0, 1.0),
            Field::opt("keep_single", "bool", "A vertex that would lose every influence keeps its largest.").def("false"),
            Field::opt("group", "string", "Only this group (a joint or a weight layer). Default: every joint."),
            Field::opt("normalize", "bool", "Scale each vertex's weights to sum to 1 afterwards.").def("false"),
            SELECT_FIELD,
        ],
        example: r#"{"op":"weights_clean","object":"body","threshold":0.01,"keep_single":true}"#,
    },
    OpSpec {
        op: "weights_adjust",
        summary: "Changes weights by a curve (Blender's Levels, Invert, Quantize), in this order: (weight + offset) x gain clamped to 0..1, invert, round to steps. Every joint's existing weights, or one group (a joint, where a vertex without it counts 0, or a weight layer). Weights at 0 are removed. Returns weights like weights_normalize.",
        fields: &[
            Field::req("object", "string", "The object."),
            Field::opt("group", "string", "Only this group (a joint or a weight layer). Default: every joint."),
            Field::opt("offset", "number", "Levels: added first.").def("0").range(-1.0, 1.0),
            Field::opt("gain", "number", "Levels: multiplies the sum.").def("1").range(0.0, 1000.0),
            Field::opt("invert", "bool", "1 - weight; needs group.").def("false"),
            Field::opt("steps", "int", "Quantize: 1 gives 0 or 1, 4 gives 0, 0.25, ... 1.").range(1.0, 1000.0),
            Field::opt("normalize", "bool", "Scale each vertex's weights to sum to 1 afterwards.").def("false"),
            SELECT_FIELD,
        ],
        example: r#"{"op":"weights_adjust","object":"body","group":"mask","gain":2,"offset":-0.25}"#,
    },
    OpSpec {
        op: "weights_mirror",
        summary: "Mirrors weights across the scene's plane axis = 0: each vertex takes the weights of the one at its mirrored position, left joints becoming right ones by name (arm_l / arm_r, hand.L, LeftArm). The sides swap, or from copies one side to the other. Every joint, or one weight layer. Vertices without a partner stay (unmatched, warned). Returns weights like weights_normalize.",
        fields: &[
            Field::req("object", "string", "The object."),
            Field::opt("axis", "string", "The mirror plane's normal.").def("\"x\"").enums(&["x", "y", "z"]),
            Field::opt("from", "string", "Copy this side to the other (vertices on the plane become symmetric). Default: the sides swap.").enums(&["positive", "negative"]),
            Field::opt("group", "string", "Only this weight layer. Default: every joint."),
            Field::opt("tolerance", "number", "How far off its mirrored position a vertex may be.").def("0.0001").above_up_to(0.0, 1.0),
            SELECT_FIELD,
        ],
        example: r#"{"op":"weights_mirror","object":"body","from":"positive"}"#,
    },
    OpSpec {
        op: "weights_smooth",
        summary: "Smooths weights (Blender's Smooth on vertex groups): each pass sets every chosen vertex's weight to (1 - factor) x its own + factor x the mean of its edge neighbours' (a neighbour without the joint counts 0). Every joint, or one group (a joint or a weight layer). Sums stay 1 only where the neighbours' do too (one group: normalize after). Over 8 joints: every joint keeps its 8 largest; one group does not enter that vertex (capped, last pass, warned). Returns weights like weights_normalize.",
        fields: &[
            Field::req("object", "string", "The object."),
            Field::opt("group", "string", "Only this group (a joint or a weight layer). Default: every joint."),
            Field::opt("factor", "number", "How far each pass moves towards the neighbour mean.").def("0.5").range(0.0, 1.0),
            Field::opt("repeat", "int", "Passes.").def("1").range(1.0, 1000.0),
            Field::opt("select", "selector", "Only these vertices change (neighbours outside are read), e.g. {\"tag\":\"top\"}; default: every vertex."),
        ],
        example: r#"{"op":"weights_smooth","object":"body","factor":0.5,"repeat":3}"#,
    },
    OpSpec {
        op: "vertex_group_add",
        summary: "Adds a weight layer: a vertex group no joint deforms, every weight 0 (fill it with vertex_group_assign; hair masks read it as vertex_group). Joints of the object's skeleton are groups already. Returns weights {group, kind}.",
        fields: &[
            Field::req("object", "string", "The object."),
            Field::req("group", "string", "The new group's name (not a vertex layer or joint already)."),
        ],
        example: r#"{"op":"vertex_group_add","object":"body","group":"hair_mask"}"#,
    },
    OpSpec {
        op: "vertex_group_rename",
        summary: "Renames a weight layer. A joint's group is named by its joint, for every object bound to the skeleton: renaming one is refused.",
        fields: &[
            Field::req("object", "string", "The object."),
            Field::req("group", "string", "The weight layer."),
            Field::req("to", "string", "Its new name."),
        ],
        example: r#"{"op":"vertex_group_rename","object":"body","group":"hair_mask","to":"scalp"}"#,
    },
    OpSpec {
        op: "vertex_group_remove",
        summary: "Removes a group from the object: a weight layer, or a joint's weights (the joint stays in the skeleton; vertices left with no weight are warned about).",
        fields: &[
            Field::req("object", "string", "The object."),
            Field::req("group", "string", "A weight layer, or a joint."),
        ],
        example: r#"{"op":"vertex_group_remove","object":"body","group":"scalp"}"#,
    },
    OpSpec {
        op: "vertex_group_assign",
        summary: "Sets a group's weight on vertices (Blender's Assign): replace, add (at most 1) or subtract (at 0 the vertex leaves the group). The group is a weight layer or a joint; with skeleton, an unskinned object is bound to it first (a prop held by a hand joint). At most 8 joints per vertex: a full vertex gives up its smallest weight if the new one is larger. Other weights are not rescaled (weights_normalize does it). Returns weights like weights_normalize.",
        fields: &[
            Field::req("object", "string", "The object."),
            Field::req("group", "string", "A joint of the object's skeleton (or of skeleton), or a weight layer."),
            Field::opt("weight", "number", "The weight.").def("1").range(0.0, 1.0),
            Field::opt("mode", "string", "replace, add or subtract.").def("\"replace\"").enums(&["replace", "add", "subtract"]),
            SELECT_FIELD,
            Field::opt("skeleton", "string", "Bind an unskinned object to this skeleton first."),
        ],
        example: r#"{"op":"vertex_group_assign","object":"sword","group":"hand_r","skeleton":"rig"}"#,
    },
    OpSpec {
        op: "vertex_group_remove_from",
        summary: "Removes vertices from a group (a joint, or a weight layer: values become 0), or from every joint with all (Blender's Remove from group). Vertices left with no weight are warned about. Returns weights like weights_normalize.",
        fields: &[
            Field::req("object", "string", "The object."),
            Field::opt("group", "string", "The group (a joint or a weight layer)."),
            Field::opt("all", "bool", "Every joint instead of group."),
            SELECT_FIELD,
        ],
        example: r#"{"op":"vertex_group_remove_from","object":"body","group":"head","select":{"in_box":{"min":[-1,0,-1],"max":[1,1,1]},"domain":"vertices"}}"#,
    },
    OpSpec {
        op: "shape_key_add",
        summary: "Adds a shape key (morph target) to object: a copy of the basis (offsets 0), the current blend (from mix), or another object's positions (from_object: same vertices, e.g. an edited duplicate). Preview and query show the blend of every key, value x (key - relative key), before modifiers; export_glb writes keys as morph targets. Returns shape_keys {keys: [{name, value, relative_to, slider, mute, max_offset, moved_vertices}], blend_max_offset}.",
        fields: &[
            Field::req("object", "string", "Object name."),
            Field::req("name", "string", "Key name, unique on the object."),
            Field::opt("from", "string", "basis: offsets 0; mix: the current blend.").def("\"basis\"").enums(&["basis", "mix"]),
            Field::opt("from_object", "string", "Instead of from: this object's vertex positions (same vertex count and order) become the key."),
            Field::opt("value", "number", "Weight, clamped to the slider range.").def("0"),
            Field::opt("relative_to", "string", "Key it is relative to (blends value x (this - that)). Default: the basis."),
            Field::opt("slider_min", "number", "Smallest value.").def("0").range(-10.0, 10.0),
            Field::opt("slider_max", "number", "Largest value.").def("1").range(-10.0, 10.0),
        ],
        example: r#"{"op":"shape_key_add","object":"head","name":"smile","from_object":"head_smile","value":1}"#,
    },
    OpSpec {
        op: "shape_key_set",
        summary: "Changes a shape key: value (the blend weight), relative_to, slider range, mute, rename. Returns shape_keys.",
        fields: &[
            Field::req("object", "string", "Object name."),
            Field::req("name", "string", "Key name."),
            Field::opt("value", "number", "Weight, clamped to the slider range."),
            Field::opt("relative_to", "string", "Key it is relative to; \"\" for the basis."),
            Field::opt("slider_min", "number", "Smallest value.").range(-10.0, 10.0),
            Field::opt("slider_max", "number", "Largest value.").range(-10.0, 10.0),
            Field::opt("mute", "bool", "Leave the key out of the blend."),
            Field::opt("rename", "string", "New name (keys relative to it follow)."),
        ],
        example: r#"{"op":"shape_key_set","object":"head","name":"smile","value":0.5}"#,
    },
    OpSpec {
        op: "shape_key_apply",
        summary: "Bakes shape keys into the mesh: without name the current blend becomes the basis and every key is removed (Blender's Apply All); with name that key's change (key - relative key, at value 1) is added to the basis and the key removed. Returns shape_keys.",
        fields: &[
            Field::req("object", "string", "Object name."),
            Field::opt("name", "string", "Key to apply. Default: the whole blend."),
        ],
        example: r#"{"op":"shape_key_apply","object":"head"}"#,
    },
    OpSpec {
        op: "shape_key_remove",
        summary: "Removes a shape key (name) or every key (all), leaving the basis as it is; keys relative to a removed key take its relative key. Returns shape_keys.",
        fields: &[
            Field::req("object", "string", "Object name."),
            Field::opt("name", "string", "Key to remove."),
            Field::opt("all", "bool", "Remove every key."),
        ],
        example: r#"{"op":"shape_key_remove","object":"head","name":"smile"}"#,
    },
    OpSpec {
        op: "shape_key_mirror",
        summary: "Mirrors a shape key across the plane axis = 0: each vertex takes the offset of the vertex at its mirrored basis position (within tolerance), the axis component negated; a left smile becomes a right one. Topology-free: vertices are matched by position. Returns shape_keys with mirrored and unmatched counts.",
        fields: &[
            Field::req("object", "string", "Object name (symmetric about the plane)."),
            Field::req("name", "string", "Key to mirror."),
            Field::opt("axis", "string", "Plane normal.").def("\"x\"").enums(&["x", "y", "z"]),
            Field::opt("tolerance", "number", "Largest distance between a mirrored position and its partner, absolute (scene units, not scaled by the object).").def("0.0001").range(0.0, 1.0),
            Field::opt("new_name", "string", "Write the result as a new key (value 0). Default: mirror in place."),
        ],
        example: r#"{"op":"shape_key_mirror","object":"head","name":"smile","new_name":"smile_right"}"#,
    },
    OpSpec {
        op: "keyframe",
        summary: "Keys joints (skeleton, or object's skeleton; pose space: in the joint's bind frame on top of its bind, like pose), shape-key weights and the object's transform at time or frame in action (made on first use, fps 24). Rotations slerp; cubic is a smooth spline (glTF CUBICSPLINE). remove deletes those keys. Returns action {name, fps, duration, channels, keys, targets, actions}.",
        fields: &[
            Field::req("action", "string", "Action (clip) name."),
            Field::opt("object", "string", "Object whose shape keys or transform are keyed (joints: its skeleton)."),
            Field::opt("skeleton", "string", "Skeleton whose joints are keyed."),
            Field::opt("time", "number", "Seconds (>= 0)."),
            Field::opt("frame", "number", "Instead of time: frame / fps."),
            Field::opt("fps", "number", "Frames per second of a new action.").def("24").range(0.0, 1000.0),
            Field::opt("interpolation", "string", "For new channels.").def("\"linear\"").enums(&["linear", "step", "cubic"]),
            Field::opt("joints", "joint transforms", "Joint -> {translation?, rotation? [x,y,z,w] | euler? degrees, scale?}; parts left out are not keyed."),
            Field::opt("shape_keys", "name weights", "Shape key -> weight."),
            Field::opt("transform", "object", "The object's transform on top of its mesh, about its own origin and axes (the scene's, when it has no transform of its own; see set_origin). Set by its first key; it moves with the object.").children(TRS_FIELDS),
            Field::opt("remove", "bool", "Delete the named channels' keys at this time (joints: {} removes all three parts).").def("false"),
        ],
        example: r#"{"op":"keyframe","action":"wave","skeleton":"arm_rig","frame":12,"joints":{"lower":{"euler":[45,0,0]}}}"#,
    },
    OpSpec {
        op: "sample_action",
        summary: "Evaluates action at time (or frame) and poses what it drives: every skinned object bound to an animated skeleton (as pose does; joints not in the action go to bind), shape-key values, object transforms. One undo step. Returns action (time, posed) and pose for the first object posed.",
        fields: &[
            Field::req("action", "string", "Action name."),
            Field::opt("time", "number", "Seconds; before the first key the first value, after the last the last.").def("0"),
            Field::opt("frame", "number", "Instead of time: frame / the action's fps."),
        ],
        example: r#"{"op":"sample_action","action":"wave","frame":6}"#,
    },
    OpSpec {
        op: "delete_action",
        summary: "Deletes an action. Returns action {name, actions} (actions: the ones left).",
        fields: &[Field::req("action", "string", "Action name.")],
        example: r#"{"op":"delete_action","action":"wave"}"#,
    },
    OpSpec {
        op: "constraint_add",
        summary: "Constrains a joint, live on top of the pose. constraint.type: ik (joint reaches target; chain_length joints above turn, default 2; pole, limits, max_stretch), copy_location / copy_rotation / copy_scale / copy_transforms (axes, invert, offset, mix), limit_location / limit_rotation / limit_scale (x, y, z: [min,max]), damped_track, track_to, stretch_to (track_axis), child_of. target: a joint or [x,y,z]; or target_object. All: influence 0..1, mute; copy and limit: space world|pose|local. --long lists every key. Loops are refused. glTF has none: constraint_bake before export. Returns constraints {skeleton, list, order, joints (positions now)}.",
        fields: &[
            Field::opt("object", "string", "Skinned object. Give object or skeleton."),
            Field::opt("skeleton", "string", "Every object bound to this skeleton (a body and its clothes)."),
            Field::req("joint", "string", "The joint it moves; for ik the one that reaches the target (the hand, not the forearm)."),
            Field::req("constraint", "constraint", "Type and settings, e.g. {\"type\":\"ik\",\"target\":\"hand_ctrl\",\"chain_length\":2,\"pole\":[0,1,-1]}."),
            Field::opt("name", "string", "Default: <type>_<joint>, made unique."),
            Field::opt("index", "int", "Place in the object's list (a joint's constraints run in list order). Default: last.").at_least(0.0),
        ],
        example: r#"{"op":"constraint_add","object":"arm","joint":"hand","constraint":{"type":"ik","target":[0.4,1.2,0.3],"chain_length":2}}"#,
    },
    OpSpec {
        op: "constraint_set",
        summary: "Changes settings of a constraint (set: only the keys given; the type stays), renames it or moves it in the list. Returns constraints.",
        fields: &[
            Field::opt("object", "string", "Skinned object. Give object or skeleton."),
            Field::opt("skeleton", "string", "Every object bound to this skeleton that has the constraint."),
            Field::req("name", "string", "The constraint."),
            Field::opt("set", "constraint keys", "Settings to change, e.g. {\"influence\":0.5} or {\"mute\":true}."),
            Field::opt("rename", "string", "New name."),
            Field::opt("index", "int", "New place in the list.").at_least(0.0),
        ],
        example: r#"{"op":"constraint_set","object":"arm","name":"ik_hand","set":{"influence":0.5}}"#,
    },
    OpSpec {
        op: "constraint_remove",
        summary: "Removes a constraint (name) or every one (all); the joints go back to the pose. Returns constraints.",
        fields: &[
            Field::opt("object", "string", "Skinned object. Give object or skeleton."),
            Field::opt("skeleton", "string", "Every object bound to this skeleton."),
            Field::opt("name", "string", "The constraint."),
            Field::opt("all", "bool", "Remove every constraint.").def("false"),
        ],
        example: r#"{"op":"constraint_remove","object":"arm","name":"ik_hand"}"#,
    },
    OpSpec {
        op: "constraint_bake",
        summary: "Samples the constrained joints every step frames from start to end into a new keyframed action (linear joint channels), so the motion exports to glTF without constraints. from: the action they run on (its joints, object targets and own transform are sampled; its other channels are copied); without it the pose now is baked. Returns action.",
        fields: &[
            Field::opt("object", "string", "Skinned object. Give object or skeleton."),
            Field::opt("skeleton", "string", "Objects bound to this skeleton (the first with constraints is baked)."),
            Field::req("action", "string", "Action to write: a new name, or from's to replace it."),
            Field::opt("from", "string", "Source action. Default: the pose now."),
            Field::opt("start", "number", "First frame.").def("0"),
            Field::opt("end", "number", "Last frame (always keyed). Default: from's last key."),
            Field::opt("step", "number", "Frames between keys.").def("1"),
            Field::opt("fps", "number", "Default: from's, else 24.").range(0.0, 1000.0),
            Field::opt("remove", "bool", "Take the constraints off afterwards, so sampling the action does not apply them twice.").def("false"),
        ],
        example: r#"{"op":"constraint_bake","object":"arm","action":"reach_baked","from":"reach","remove":true}"#,
    },
    OpSpec {
        op: "cloth_simulate",
        summary: "Simulates object as cloth (XPBD) under gravity onto colliders (static or collider_motion), pins held or bound to one (pin_to), for frames frames or to rest; keeps the final shape. Metres, kg, seconds; Y up. Returns cloth {material, frames, seconds, at_rest, rest_frame, rms_speed, max_strain, p95_strain, max_stretch, max_compression, worst_edges, crossings, pinned, penetrations, max_penetration, target_distance, colliders, moving, pins_bound, pin_drift, untangle}.",
        fields: &[
            Field::req("object", "string", "The cloth: a sheet (create_primitive grid) or a garment; quads or triangles."),
            Field::opt("colliders", "string[]", "Objects the cloth collides with (closed meshes or surfaces facing the cloth); their meshes as shown are used (modifiers applied, posed if posed)."),
            Field::opt("pin", "selector", "Vertices held in place (faces pick their vertices), e.g. {\"tag\":\"top\"} or {\"vertices\":[0,40]}; default none."),
            Field::opt("frames", "int", "Frames to simulate; with until_rest the most.").def("120").range(1.0, 100000.0),
            Field::opt("until_rest", "bool", "Stop once the cloth is at rest (rms speed below 0.01 m/s for 3 frames).").def("true"),
            Field::opt("preset", "string", "Fabric preset: Blender's cloth preset of that name (wool: between Blender's Cotton and Denim), measured and matched in our units at the default 32 substeps (gaps: cotton, wool and leather stretch more, leather shears more; bench-blender/README.md \"Cloth presets\"); sets density, stretch, shear, bend and damping, and the fields below override it. Without one the solver's defaults apply (jersey: hand-picked, not calibrated). twill, twill_structured and felt are stiff fabrics for hats and caps from published fabric data (not Blender), and also set shape_stiffness.")
                .enums(&["cotton", "silk", "denim", "leather", "rubber", "wool", "jersey", "twill", "twill_structured", "felt"]),
            Field::opt("material", "string", "The older name of preset (give one of the two).")
                .enums(&["cotton", "silk", "denim", "leather", "rubber", "wool", "jersey", "twill", "twill_structured", "felt"]),
            Field::opt("density", "number", "Mass per area (kg/m²); default 0.15.").range(1e-6, 1e4),
            Field::opt("stretch", "number", "Stretch stiffness (N/m); default 5000.").range(0.0, 1e12),
            Field::opt("shear", "number", "Shear stiffness of quad diagonals (N/m); default 500.").range(0.0, 1e12),
            Field::opt("bend", "number", "Bending stiffness (N·m); default 1e-5.").range(0.0, 1e6),
            Field::opt("damping", "number", "Velocity damping (1/s); default 1.").range(0.0, 1e4),
            Field::opt("thickness", "number", "Distance kept from colliders. Stiff cloth with shape matching (no self-collision) rests between half and the whole of it from a collider.").def("0.005").range(0.0, 1e3),
            Field::opt("friction", "number", "Friction coefficient against colliders.").def("0.5").range(0.0, 100.0),
            Field::opt("self_collision", "bool", "Self-collision (opt-in): keep vertices off the cloth's own triangles. Up to about 2.4x the time where the cloth moves unevenly and one more collider in the work budget; on the benchmark's table cloth and sphere drape it leaves more crossing face pairs than without it. Refused when parts of the cloth lie in each other: more than 256 near pairs a free vertex (at least 16.8 million, at most 67.1 million).").def("false"),
            Field::opt("self_exclusion", "string", "Which pairs self-collision leaves out: rings (triangles within four links of a vertex, the default; a crease folding one to three edges onto itself can pass through) or rest (only triangles nearer than the contact distance at rest along the cloth, so creases are held apart; at most 64 candidate triangles a vertex, the nearest, so where more are in reach a layer can still pass through). rest is slower and charged to the call's work and memory budgets.").enums(&["rings", "rest"]).def("\"rings\""),
            Field::opt("gravity", "number[3]", "Gravity (m/s²).").def("[0,-9.81,0]"),
            Field::opt("fps", "number", "Frames per second.").def("24").range(1e-3, 1e4),
            Field::opt("substeps", "int", "Solver substeps per frame (more: stiffer and slower).").def("32").range(1.0, 256.0),
            Field::opt("look", "object", "How the cloth renders and exports ({} for all defaults): subdivide then solidify modifiers at the end of the stack, replacing trailing subdivide/solidify entries; the simulation itself is unchanged. export_glb's auto normals shade folds smooth where neighbouring faces meet at under 30 degrees, sharper creases and the rims hard.").children(&[
                Field::opt("thickness", "number", "Wall thickness (m); 0 = none.").def("0.003").range(0.0, 1e9),
                Field::opt("offset", "number", "Wall placement: 0 centred on the cloth, -1 against its normals, 1 along them.").def("0").range(-1.0, 1.0),
                Field::opt("subdivide", "int", "Catmull-Clark levels before the thickness.").def("1").range(0.0, 3.0),
            ]),
            Field::opt("collider_motion", "collider_motion[]", "Colliders that move while the cloth simulates: per listed collider, keys [{frame, rotations?: joint -> [rx,ry,rz] degrees (skinned colliders, as in pose), rotate?: [rx,ry,rz] degrees about pivot, translate?: [x,y,z]}] with increasing frames (0 = the start), interpolated linearly; pivot defaults to the origin. The collider objects are not changed."),
            Field::opt("pin_to", "string", "A collider (in colliders) the pin vertices are bound to: each keeps its closest surface point at frame 0 and its offset from it as the collider moves (a waistband, a collar)."),
            Field::opt("union_colliders", "string[]", "Colliders (in colliders) made of separate closed shells that overlap, like a dress_form with arms: each collides as the union of its shells (faces buried inside another shell are not surface, so a point in the torso by the armpit reads inside; a shell wound inside out is a cavity and kept). Static only: refused with collider_motion or pin_to. At most 64 shells. Default none: every face is surface."),
            Field::opt("regions", "cloth_region[]", "Parts of the cloth with their own stiffness (a cap's interfaced front panels): [{select, bend_scale?, stretch_scale?, shape_stiffness?}], multipliers (0..=1e6, default 1) of bend and of stretch and shear on the selected vertices; a constraint takes the mean of its vertices' multipliers, later regions win where they overlap, per multiplier; at most 64; attachments to pins are not scaled. shape_stiffness sets the region's shape matching."),
            Field::opt("solver_iterations", "int", "Constraint iterations per substep, each with a contact pass; stiff cloth: more iterations at fewer substeps.").def("1").range(1.0, 64.0),
            Field::opt("shape_stiffness", "number", "Shape matching (1/s², 0 = off): overlapping clusters pull the cloth towards their best rigid fit of its modelled shape, so a hat's brim or a cap's crown holds its shape with few substeps. Measured at 8 substeps: a cap's back panels show no ripples from 3e4 up, the same at 2.2k, 5.1k and 10.6k vertices; a 10 cm strip clamped at one end drops 3.6 mm at 1e5 and 2.6 mm at 1e7 (98 mm without). Touching cloth rests between half and the whole thickness from a collider. Without self-collision only: with it the strain where the cloth touches a collider grows on finer meshes. twill, twill_structured and felt set it.").range(0.0, 1e9),
            Field::opt("shape_radius", "number", "Radius of the smallest shape-matching clusters (m); default a tenth of the square root of the stiff area (the same clusters at any mesh density), at least one mean edge (a smaller value is raised to it).").range(0.0, 1e3),
            Field::opt("shape_levels", "int", "Shape-matching cluster sizes, each 3x the last, solved coarsest first.").def("3").range(1.0, 4.0),
            Field::opt("rest_object", "string", "An object with the cloth's vertex slots and faces whose shape is the cloth's rest: its edge lengths and areas (unless rest_from_pattern) and, by default, its bending angles; the cloth starts where it is."),
            Field::opt("rest_from_pattern", "bool", "Rest at the flat sewing pattern: the corner UVs (uv0) are pattern metres, as garment writes them, so every edge rests at its length in its panel (a seam edge at the mean of its two sides), flat by default; seams are where the UVs break. Triangles only."),
            Field::opt("rest_bend", "string", "Rest bending angles: flat (cut cloth), start (the shape it starts in) or rest_object (its angles); by default rest_object with one, else flat with rest_from_pattern, else start.").enums(&["flat", "start", "rest_object"]),
            Field::opt("bend_model_from", "string", "Which angle picks each hinge's bending model: target (its rest angle) or start (isometric only where the start is flat too, so a hinge bent at the start bends towards its rest); by default target. Refused when the rest angles are the start's and no seam_bend_deg is given.").enums(&["target", "start"]),
            Field::opt("seam_bend_deg", "number", "With rest_from_pattern: rest angle across seams in degrees, positive convex seen from the side the faces face (as on a ball); default as rest_bend.").range(-180.0, 180.0),
            Field::opt("worst_edges", "int", "Edges furthest from their rest length listed in the reply's worst_edges ({a, b: vertices, rest, length, strain = length / rest - 1}, largest |strain| first; 8 shows where it stretches most); 0: none, the list is left out (max_stretch and max_compression are always there).").def("0").range(0.0, 1024.0),
            Field::opt("target_object", "string", "A surface to pull the cloth onto (its mesh as shown, either side out): each substep every cloth vertex within target_max_dist is drawn towards its closest point there by a critically damped spring along that direction (implicit; it never passes the surface, motion along it is free), before the contact pass, so the cloth settles inside a given outside shape while its own lengths and bending make its folds (a garment in an approved silhouette). Reply target_distance {mean, p95, max} (m, over the free vertices). Charged as one more collider. CPU only."),
            Field::opt("target_strength", "number", "With target_object: the pull's rate r (1/s; stiffness r², damping 2r per unit mass; under gravity alone a vertex hangs g / r² short of the surface; 0 = off).").def("20").range(0.0, 1e4),
            Field::opt("target_max_dist", "number", "With target_object: only vertices this close to it are pulled (m).").def("0.05").above_up_to(0.0, 1e3),
            Field::opt("target_regions", "cloth_target_region[]", "With target_object: [{select, weight}], multipliers (0..=1000, default 1) of target_strength on the selected vertices; later regions win where they overlap; at most 64."),
            Field::opt("check_crossings", "bool", "Count the cloth's face pairs that pass through each other before and after the run (triangles sharing an edge are not tested; coplanar overlap is not counted): reply crossings {before, after, new, new_exact, before_pairs, after_pairs, complete} (the first 16 pairs, sorted; new: pairs crossing after that did not before, a lower bound unless new_exact; complete false if a scan stopped at its cap of 16,777,216 tested pairs or 4x that many visits), and a warning if the run made new ones (or, when new is 0 but not exact, that it cannot tell). About 10 ms a scan on the default 6k-vertex shirt; charged to the call's work and memory budgets.").def("false"),
            Field::opt("untangle", "bool", "After the run, untangle the cloth where it passes through itself (crossing regions pulled apart, smoothed, drawn back towards their rest lengths and pushed out of the colliders; pins never move, and a run that gains nothing changes nothing): reply untangle {before, before_complete, after, complete, rounds, moved, max_move} (crossing triangle pairs, each face fanned from its first corner as the cloth is; check_crossings counts face pairs of the faces split as triangulate does, so on a mesh of triangles both count the same pairs when their scans are complete, and on quads or larger faces they can differ), and a warning if any are left; at_rest, rest_frame and rms_speed still describe the run before it. Charged to the call's work and memory budgets.").def("false"),
            #[cfg(feature = "gpu")]
            Field::opt("backend", "string", "Where it runs (only in builds with the gpu feature): cpu (deterministic), gpu (any adapter, software ones included) or auto (the GPU only on real hardware and for a big enough cloth). A GPU failure falls back to the CPU with a warning; the reply's cloth.backend says which ran and why.").def("\"cpu\"").enums(&["auto", "cpu", "gpu"]),
        ],
        example: r#"{"op":"cloth_simulate","object":"cloth","colliders":["table"],"preset":"cotton","frames":96,"look":{"thickness":0.003,"subdivide":1}}"#,
    },
    OpSpec {
        op: "hair_generate",
        summary: "Adds a hair object: guide strands grown straight along the smooth normal of a mesh (Blender's Generate Hair Curves). Roots are attached to the surface's triangles and spread evenly (stratified, seeded). Returns hair {kind, strands, points, points_per_strand, surface, length [min, mean, max], radius, colored}. Hair objects take hair_* ops, query, export_glb (LINES primitive with _RADIUS), rename_object and delete_object; mesh ops refuse them.",
        fields: &[
            Field::req("object", "string", "The surface mesh."),
            Field::opt("name", "string", "New object name. Default: hair, made unique."),
            Field::opt("count", "int", "Exact strand count (before min_distance). Default 1000 when density is not given.").range(0.0, 4294967295.0),
            Field::opt("density", "number", "Strands per square unit of (masked) surface, instead of count.").positive(),
            Field::opt("seed", "int", "Random seed.").def("0").range(0.0, 4294967295.0),
            Field::opt("length", "number", "Strand length.").def("0.1").positive(),
            Field::opt("length_random", "number", "Random shortening: lengths fall in [length x (1 - length_random), length].").def("0").range(0.0, 1.0),
            Field::opt("points", "int", "Points per strand, root to tip.").def("8").range(2.0, 1024.0),
            Field::opt("length_group", "string", "Length map: a vertex group of the surface (vertex float layer or bone weights, 0..1) scaling each strand's length at its root (long fur on the back, short on the face)."),
            Field::opt("faces", "int[]", "Grow only from these faces of the surface."),
            Field::opt("tag", "string", "Grow only from faces carrying this tag (top, side, cap, ... or a user tag)."),
            Field::opt("selected", "bool", "Grow only from the surface's selected faces.").def("false"),
            Field::opt("vertex_group", "string", "Density weight per vertex (0..1): a vertex float layer of this name, or a bone of the surface's skeleton (its skin weights), like a Blender vertex group."),
            Field::opt("density_texture", "object", "Density map {image, channel?, uv?, invert?}: an image sampled at each root's UV; a root is kept with probability equal to the value (seeded, before min_distance), so count is the number before the map.").children(TEXTURE_MASK_FIELDS),
            Field::opt("length_texture", "object", "Length map {image, channel?, uv?, invert?}: an image sampled at each root's UV (0..1) scaling the strand's length (with length_group, both apply).").children(TEXTURE_MASK_FIELDS),
            Field::opt("min_distance", "number", "Minimum distance between roots (Poisson-disk style); closer roots are dropped, so fewer than count may remain. 0: off.").def("0").range(0.0, 1e9),
            Field::opt("radius", "number", "Strand radius at the root (width; written to glTF as _RADIUS).").def("0.0005").range(0.0, 1e9),
            Field::opt("tip_radius", "number", "Strand radius at the tip (linear taper along the strand).").def("0").range(0.0, 1e9),
        ],
        example: r#"{"op":"hair_generate","object":"head","name":"guides","count":300,"length":0.15,"points":8}"#,
    },
    OpSpec {
        op: "hair_interpolate",
        summary: "Adds a hair object of child strands interpolated from a guide hair object (Blender's Interpolate Hair Curves), rooted on the guides' surface: each child blends the shapes of its nearest guides (weights fall to zero smoothly, so shapes change continuously), turned to the surface normal at its root. Width and melanin blend from the guides. Returns hair like hair_generate (kind children, guides).",
        fields: &[
            Field::req("object", "string", "The guide hair object (from hair_generate)."),
            Field::opt("name", "string", "New object name. Default: <object>_children, made unique."),
            Field::opt("count", "int", "Exact child count. Default: 10 per guide when density is not given.").range(0.0, 4294967295.0),
            Field::opt("density", "number", "Children per square unit of (masked) surface, instead of count.").positive(),
            Field::opt("seed", "int", "Random seed.").def("0").range(0.0, 4294967295.0),
            Field::opt("guides", "int", "Guides blended per child (1 copies the nearest guide).").def("4").range(1.0, 31.0),
            Field::opt("points", "int", "Points per child. Default: the guides' (resampled by arc length when they differ).").range(2.0, 1024.0),
            Field::opt("follow_normal", "bool", "Turn each guide's shape from the normal at its root to the normal at the child's root.").def("true"),
            Field::opt("part_by_islands", "bool", "Blend only guides on the child's own mesh island (when the surface has several and guides exist there).").def("true"),
            Field::opt("faces", "int[]", "Grow only from these faces of the surface."),
            Field::opt("tag", "string", "Grow only from faces carrying this tag (top, side, cap, ... or a user tag)."),
            Field::opt("selected", "bool", "Grow only from the surface's selected faces.").def("false"),
            Field::opt("vertex_group", "string", "Density weight per vertex (0..1): a vertex float layer of this name, or a bone of the surface's skeleton (its skin weights), like a Blender vertex group."),
            Field::opt("density_texture", "object", "Density map {image, channel?, uv?, invert?}: an image sampled at each root's UV; a root is kept with probability equal to the value (seeded, before min_distance), so count is the number before the map.").children(TEXTURE_MASK_FIELDS),
            Field::opt("min_distance", "number", "Minimum distance between roots (Poisson-disk style); closer roots are dropped, so fewer than count may remain. 0: off.").def("0").range(0.0, 1e9),
            Field::opt("radius", "number", "Root radius of every child. Default: blended from the guides.").range(0.0, 1e9),
            Field::opt("tip_radius", "number", "Tip radius of every child. Default: blended from the guides.").range(0.0, 1e9),
        ],
        example: r#"{"op":"hair_interpolate","object":"guides","name":"hair","count":20000,"guides":4}"#,
    },
    OpSpec {
        op: "hair_trim",
        summary: "Cuts or grows every strand of a hair object to a length (Blender's Trim Hair Curves): the shape is kept up to the cut, points are respaced along the strand, a longer target extends the tip; roots never move. Returns hair (the new lengths).",
        fields: &[
            Field::req("object", "string", "The hair object."),
            Field::opt("length", "number", "New length for every strand (replace).").positive(),
            Field::opt("factor", "number", "Scale each strand's length instead (0.5 halves).").def("1").positive(),
            Field::opt("random", "number", "Random shortening per strand: target x (1 - random x r).").def("0").range(0.0, 1.0),
            Field::opt("seed", "int", "Seed of random.").def("0").range(0.0, 4294967295.0),
            Field::opt("faces", "int[]", "Only strands rooted on these faces of the surface."),
            Field::opt("tag", "string", "Only strands rooted on faces with this tag."),
            Field::opt("selected", "bool", "Only strands rooted on the surface's selected faces.").def("false"),
            Field::opt("vertex_group", "string", "Strength per strand from a vertex group of the surface (vertex float layer or bone skin weights) at the root."),
            Field::opt("texture", "object", "Strength per strand from an image {image, channel?, uv?, invert?} sampled at the root's UV (a painted map; multiplies the other masks).").children(TEXTURE_MASK_FIELDS),
        ],
        example: r#"{"op":"hair_trim","object":"hair","length":0.05,"random":0.3}"#,
    },
    OpSpec {
        op: "hair_smooth",
        summary: "Smooths the strands of a hair object (Blender's Smooth Hair Curves): Laplacian passes on the points after the root, then segment lengths restored (preserve_length).",
        fields: &[
            Field::req("object", "string", "The hair object."),
            Field::opt("amount", "number", "Blend of the smoothed shape.").def("1").range(0.0, 1.0),
            Field::opt("iterations", "int", "Passes.").def("10").range(0.0, 1000.0),
            Field::opt("weight", "number", "Step per pass toward the neighbours' midpoint.").def("0.5").range(0.0, 1.0),
            Field::opt("lock_tips", "bool", "Keep the tips in place.").def("false"),
            Field::opt("preserve_length", "bool", "Restore every segment's length afterwards.").def("true"),
            Field::opt("faces", "int[]", "Only strands rooted on these faces of the surface."),
            Field::opt("tag", "string", "Only strands rooted on faces with this tag."),
            Field::opt("selected", "bool", "Only strands rooted on the surface's selected faces.").def("false"),
            Field::opt("vertex_group", "string", "Strength per strand from a vertex group of the surface (vertex float layer or bone skin weights) at the root."),
            Field::opt("texture", "object", "Strength per strand from an image {image, channel?, uv?, invert?} sampled at the root's UV (a painted map; multiplies the other masks).").children(TEXTURE_MASK_FIELDS),
        ],
        example: r#"{"op":"hair_smooth","object":"hair","iterations":20}"#,
    },
    OpSpec {
        op: "hair_straighten",
        summary: "Straightens strands (Blender's Straighten Hair Curves, matched as measured on 5.0.1): mode root pulls every point toward the root by amount x the shape profile, then restores segment lengths, so with shape 0 nothing changes and a shape straightens the tip part; mode line pulls toward the root-to-tip line.",
        fields: &[
            Field::req("object", "string", "The hair object."),
            Field::opt("amount", "number", "Blend; negative values push away.").def("1").range(-1.0, 1.0),
            Field::opt("shape", "number", "Shape profile as in Blender's hair node groups: 0 even, 0.5 growing linearly from the root, 1 only at the tip; negative values reverse it.").def("0").range(-1.0, 1.0),
            Field::opt("preserve_length", "bool", "Restore every segment's length afterwards.").def("true"),
            Field::opt("mode", "string", "root: as Blender; line: toward the straight root-to-tip line.").def("\"root\"").enums(&["root", "line"]),
            Field::opt("faces", "int[]", "Only strands rooted on these faces of the surface."),
            Field::opt("tag", "string", "Only strands rooted on faces with this tag."),
            Field::opt("selected", "bool", "Only strands rooted on the surface's selected faces.").def("false"),
            Field::opt("vertex_group", "string", "Strength per strand from a vertex group of the surface (vertex float layer or bone skin weights) at the root."),
            Field::opt("texture", "object", "Strength per strand from an image {image, channel?, uv?, invert?} sampled at the root's UV (a painted map; multiplies the other masks).").children(TEXTURE_MASK_FIELDS),
        ],
        example: r#"{"op":"hair_straighten","object":"hair","amount":0.5,"shape":0.5}"#,
    },
    OpSpec {
        op: "hair_clump",
        summary: "Pulls strands together onto clump centres (Blender's Clump Hair Curves): children onto the guides they came from, onto another hair object's strands (guides), or onto centres picked among the strands one per guide_distance. Roots never move; the pull grows toward the tip.",
        fields: &[
            Field::req("object", "string", "The hair object."),
            Field::opt("guides", "string", "Hair object whose strands are the centres. Default: the guides the children came from."),
            Field::opt("guide_distance", "number", "Instead: pick centres among the strands themselves, one per occupied cube of this side (seeded).").positive(),
            Field::opt("factor", "number", "Pull at the tip.").def("1").range(0.0, 1.0),
            Field::opt("shape", "number", "Shape profile as in Blender's hair node groups: 0 even, 0.5 growing linearly from the root, 1 only at the tip; negative values reverse it.").def("0.5").range(-1.0, 1.0),
            Field::opt("tip_spread", "number", "Spread kept at the tips (seeded per strand).").def("0").range(0.0, 1e9),
            Field::opt("seed", "int", "Seed of tip_spread and of centre picking.").def("0").range(0.0, 4294967295.0),
            Field::opt("preserve_length", "bool", "Restore every segment's length afterwards.").def("false"),
            Field::opt("faces", "int[]", "Only strands rooted on these faces of the surface."),
            Field::opt("tag", "string", "Only strands rooted on faces with this tag."),
            Field::opt("selected", "bool", "Only strands rooted on the surface's selected faces.").def("false"),
            Field::opt("vertex_group", "string", "Strength per strand from a vertex group of the surface (vertex float layer or bone skin weights) at the root."),
            Field::opt("texture", "object", "Strength per strand from an image {image, channel?, uv?, invert?} sampled at the root's UV (a painted map; multiplies the other masks).").children(TEXTURE_MASK_FIELDS),
        ],
        example: r#"{"op":"hair_clump","object":"hair","factor":0.8,"tip_spread":0.002}"#,
    },
    OpSpec {
        op: "hair_frizz",
        summary: "Random offsets along the strands (Blender's Frizz Hair Curves, matched to its measured statistics), seeded; cumulative makes wandering strands (offsets add up point by point, so strands with more points wander further, as in Blender).",
        fields: &[
            Field::req("object", "string", "The hair object."),
            Field::opt("distance", "number", "Size of the random offsets.").def("0.01").range(0.0, 1e9),
            Field::opt("shape", "number", "Shape profile as in Blender's hair node groups: 0 even, 0.5 growing linearly from the root, 1 only at the tip; negative values reverse it.").def("0.5").range(-1.0, 1.0),
            Field::opt("cumulative", "bool", "Accumulate offsets along the strand.").def("true"),
            Field::opt("seed", "int", "Seed.").def("0").range(0.0, 4294967295.0),
            Field::opt("preserve_length", "bool", "Restore every segment's length afterwards.").def("false"),
            Field::opt("faces", "int[]", "Only strands rooted on these faces of the surface."),
            Field::opt("tag", "string", "Only strands rooted on faces with this tag."),
            Field::opt("selected", "bool", "Only strands rooted on the surface's selected faces.").def("false"),
            Field::opt("vertex_group", "string", "Strength per strand from a vertex group of the surface (vertex float layer or bone skin weights) at the root."),
            Field::opt("texture", "object", "Strength per strand from an image {image, channel?, uv?, invert?} sampled at the root's UV (a painted map; multiplies the other masks).").children(TEXTURE_MASK_FIELDS),
        ],
        example: r#"{"op":"hair_frizz","object":"hair","distance":0.004,"seed":2}"#,
    },
    OpSpec {
        op: "hair_curl",
        summary: "Coils strands into helices (Blender's Curl Hair Curves, matched as measured on 5.0.1): strands are subdivided, then each coils around its own line, or with guide_distance around its guide's line (strands of a guide share its coil), the radius ramping up over start, each strand with a seeded phase.",
        fields: &[
            Field::req("object", "string", "The hair object."),
            Field::opt("radius", "number", "Helix radius.").def("0.01").range(0.0, 1e9),
            Field::opt("frequency", "number", "Blender's Frequency: 3 x frequency turns per unit of strand length.").def("10").range(-1e6, 1e6),
            Field::opt("start", "number", "Arc fraction where the coil reaches its full radius.").def("0.1").range(0.0, 1.0),
            Field::opt("factor", "number", "Strength.").def("1").range(0.0, 1.0),
            Field::opt("factor_start", "number", "Radius multiplier at the root end.").def("1").range(-1000.0, 1000.0),
            Field::opt("factor_end", "number", "Radius multiplier at the tip end.").def("1").range(-1000.0, 1000.0),
            Field::opt("subdivision", "int", "Points inserted in every segment first; a strand of m points gets (m - 1) x (subdivision + 1) + 1, at most 1024.").def("1").range(0.0, 64.0),
            Field::opt("guide_distance", "number", "Guides at least this far apart; every strand coils around its guide's line. Default: each strand its own guide.").positive(),
            Field::opt("random_offset", "number", "Random phase per strand, fraction of a turn.").def("0.25").range(0.0, 1.0),
            Field::opt("seed", "int", "Seed.").def("0").range(0.0, 4294967295.0),
            Field::opt("faces", "int[]", "Only strands rooted on these faces of the surface."),
            Field::opt("tag", "string", "Only strands rooted on faces with this tag."),
            Field::opt("selected", "bool", "Only strands rooted on the surface's selected faces.").def("false"),
            Field::opt("vertex_group", "string", "Strength per strand from a vertex group of the surface (vertex float layer or bone skin weights) at the root."),
            Field::opt("texture", "object", "Strength per strand from an image {image, channel?, uv?, invert?} sampled at the root's UV (a painted map; multiplies the other masks).").children(TEXTURE_MASK_FIELDS),
        ],
        example: r#"{"op":"hair_curl","object":"hair","radius":0.006,"frequency":10,"subdivision":1}"#,
    },
    OpSpec {
        op: "hair_comb",
        summary: "Combs strands along a direction (or a direction field: a vertex vector layer of the surface, sampled at each root), the headless counterpart of Blender's comb brush. The direction is laid onto the surface plane at the root plus lift x the normal; every segment length is kept.",
        fields: &[
            Field::req("object", "string", "The hair object."),
            Field::opt("direction", "number[3]", "Direction for every strand.").def("[0,-1,0]"),
            Field::opt("field", "string", "Instead of direction: a vertex Vec3 layer of the surface (a flow map)."),
            Field::opt("direction_texture", "object", "Instead of direction: a flow map {image, uv?}, an image in the surface's UV layout: red is the flow along +u (right in the image), green up the image, each 0.5 + 0.5 x component; (0.5, 0.5) leaves a strand alone.").children(FLOW_TEXTURE_FIELDS),
            Field::opt("amount", "number", "How far each segment turns to the combed direction.").def("1").range(0.0, 1.0),
            Field::opt("lift", "number", "Lift off the surface.").def("0.2").range(0.0, 1.0),
            Field::opt("shape", "number", "Shape profile as in Blender's hair node groups: 0 even, 0.5 growing linearly from the root, 1 only at the tip; negative values reverse it.").def("0").range(-1.0, 1.0),
            Field::opt("faces", "int[]", "Only strands rooted on these faces of the surface."),
            Field::opt("tag", "string", "Only strands rooted on faces with this tag."),
            Field::opt("selected", "bool", "Only strands rooted on the surface's selected faces.").def("false"),
            Field::opt("vertex_group", "string", "Strength per strand from a vertex group of the surface (vertex float layer or bone skin weights) at the root."),
            Field::opt("texture", "object", "Strength per strand from an image {image, channel?, uv?, invert?} sampled at the root's UV (a painted map; multiplies the other masks).").children(TEXTURE_MASK_FIELDS),
        ],
        example: r#"{"op":"hair_comb","object":"hair","direction":[0,-1,0.3],"amount":0.8}"#,
    },
    OpSpec {
        op: "hair_set_attributes",
        summary: "Sets per-strand attributes of a hair object (a mask blends: a strand of strength w moves w of the way, so a vertex group is a painted map): width taper (radius at root and tip), melanin and melanin_redness (Principled Hair style, 0..1) with seeded per-strand variation, or a linear RGB colour override. Exported as _RADIUS, _MELANIN, _MELANIN_REDNESS and COLOR_0.",
        fields: &[
            Field::req("object", "string", "The hair object."),
            Field::opt("radius", "number", "Root radius.").range(0.0, 1e9),
            Field::opt("tip_radius", "number", "Tip radius.").range(0.0, 1e9),
            Field::opt("melanin", "number", "Eumelanin: 0 white/blond .. 1 black.").range(0.0, 1.0),
            Field::opt("melanin_redness", "number", "Pheomelanin share: red tint.").range(0.0, 1.0),
            Field::opt("color", "number[3]", "Linear RGB override (0..1 each)."),
            Field::opt("clear_color", "bool", "Remove the colour override.").def("false"),
            Field::opt("melanin_variation", "number", "Random +- spread of melanin per strand.").def("0").range(0.0, 1.0),
            Field::opt("redness_variation", "number", "Random +- spread of redness per strand.").def("0").range(0.0, 1.0),
            Field::opt("seed", "int", "Seed of the variation.").def("0").range(0.0, 4294967295.0),
            Field::opt("faces", "int[]", "Only strands rooted on these faces of the surface."),
            Field::opt("tag", "string", "Only strands rooted on faces with this tag."),
            Field::opt("selected", "bool", "Only strands rooted on the surface's selected faces.").def("false"),
            Field::opt("vertex_group", "string", "Strength per strand from a vertex group of the surface (vertex float layer or bone skin weights) at the root."),
            Field::opt("texture", "object", "Strength per strand from an image {image, channel?, uv?, invert?} sampled at the root's UV (a painted map; multiplies the other masks).").children(TEXTURE_MASK_FIELDS),
        ],
        example: r#"{"op":"hair_set_attributes","object":"hair","radius":0.0006,"tip_radius":0.0001,"melanin":0.7,"melanin_variation":0.1}"#,
    },
    OpSpec {
        op: "hair_stroke",
        summary: "One brush stroke on a hair object (Blender's curves sculpt brushes, headless): a polyline on the surface with a radius and falloff; each strand's strength comes from its root's distance to it. Brushes: comb, snake_hook, grow_shrink, cut, pinch, puff, smooth, slide, delete, add, density, select. Deterministic; one undo step. Returns hair and stroke {touched, added, removed}.",
        fields: &[
            Field::req("object", "string", "The hair object."),
            Field::req("brush", "string", "The brush: comb (lay along the stroke), snake_hook (drag strand points along the path), slide (move roots along the surface by the stroke's last minus first point), grow_shrink (scale lengths by factor), cut (to length), pinch (tips toward the line), puff (raise toward the normal), smooth, delete, add (count new strands shaped from their neighbours), density (thin or fill toward a density), select (paint the surface vertex group paint_group toward value; other brushes and hair ops then take it as vertex_group, like Blender's selection).").enums(&["comb", "snake_hook", "grow_shrink", "cut", "pinch", "puff", "smooth", "slide", "delete", "add", "density", "select"]),
            Field::opt("points", "number[3][]", "The stroke line [[x,y,z],...] on or near the surface (1+ points; one is a dab; at most 4096)."),
            Field::opt("surface_points", "surface_point[]", "Instead of points: [{face, weights}] points on the surface mesh (weights per face corner)."),
            Field::req("radius", "number", "Brush radius around the line.").positive(),
            Field::opt("falloff", "string", "Strength from the line out to the radius.").def("\"smooth\"").enums(&["smooth", "linear", "constant"]),
            Field::opt("strength", "number", "Overall strength.").def("1").range(0.0, 1.0),
            Field::opt("lift", "number", "comb: lift off the surface.").def("0.2").range(0.0, 1.0),
            Field::opt("factor", "number", "grow_shrink: length factor at full strength (2 doubles, 0.5 halves).").def("1.5").range(0.0, 1000.0),
            Field::opt("length", "number", "cut: length left (required); add: length of new strands when the object has none to copy.").range(0.0, 1e9),
            Field::opt("count", "int", "add: strands to add.").def("100").range(0.0, 4294967295.0),
            Field::opt("strand_points", "int", "add: points per new strand when there is nothing to copy.").def("8").range(2.0, 1024.0),
            Field::opt("iterations", "int", "smooth: passes at full strength.").def("5").range(0.0, 1000.0),
            Field::opt("density", "number", "density: target roots per unit area (required).").positive(),
            Field::opt("seed", "int", "add, density: seed.").def("0").range(0.0, 4294967295.0),
            Field::opt("paint_group", "string", "select: the surface's vertex group to paint (vertex float layer; created at 0 when missing; required)."),
            Field::opt("value", "number", "select: the weight painted toward (0 deselects).").def("1").range(0.0, 1.0),
            Field::opt("faces", "int[]", "Only strands rooted on these faces of the surface (not select)."),
            Field::opt("tag", "string", "Only strands rooted on faces with this tag (not select)."),
            Field::opt("selected", "bool", "Only strands rooted on the surface's selected faces (not select).").def("false"),
            Field::opt("vertex_group", "string", "Strength per strand from a vertex group of the surface at the root, e.g. one painted with select (not select)."),
            Field::opt("texture", "object", "Strength per strand from an image {image, channel?, uv?, invert?} sampled at the root's UV (multiplies the other masks; add and density grow new strands with probability = value) (not select).").children(TEXTURE_MASK_FIELDS),
        ],
        example: r#"{"op":"hair_stroke","object":"hair","brush":"comb","points":[[0,0.1,0.05],[0,0,0.1]],"radius":0.04}"#,
    },
    OpSpec {
        op: "hair_cards",
        summary: "Builds game hair cards from a hair object: the strands are clustered into card strips that follow each clump, at several levels of detail (one mesh object per level, <name>_lod0 finest; coarser levels are merges of finer cards). Each card has atlas UVs (uv0: one cell of atlas_grid per texture variant, root at the top of the cell, tip at the bottom), normals facing away from the surface and tangents along +u (the strand runs along the bitangent, for anisotropic hair shading). Render double-sided with an alpha texture. Suits hair that clumps; for short fur that does not clump, use hair_fur (shells and fins cover its silhouette better; they use a tiling texture, not the groom's strands). Returns hair_cards (objects, cards and triangles per level).",
        fields: &[
            Field::req("object", "string", "The hair object (from hair_generate or hair_interpolate)."),
            Field::opt("name", "string", "Base name of the new objects; level k is <name>_lod<k>. Default: <object>_cards (made unique)."),
            Field::opt("cards", "int[]", "Cards per level, finest first, each at most the previous (1..=8 levels, each 1..=1048576). Default: three levels, strands/25 capped at 2000, then a third and a ninth."),
            Field::opt("max_segments", "int[]", "Most segments per card per level (1..=64); the last value repeats. Straight clumps use fewer.").def("[10, 6, 4]"),
            Field::opt("atlas_grid", "int[2]", "Atlas cells [columns, rows] (1..=4096 each); cards pick a cell by width-to-length class.").def("[8, 2]"),
            Field::opt("min_width", "number", "Narrowest card.").def("0.002").range(0.0, 1e9),
            Field::opt("max_width", "number", "Widest card; 0: no limit.").def("0").range(0.0, 1e9),
            Field::opt("bake", "object", "Bake card textures from the strands into the atlas and give every level one material <name>: base colour + alpha (alpha_mode mask), strand flow as a KHR_materials_anisotropy map, double sided. Images <name>_color, <name>_flow, <name>_data (R depth, G root-tip, B strand id, A alpha; session only). {} bakes with the defaults.").children(HAIR_BAKE_FIELDS),
        ],
        example: r#"{"op":"hair_cards","object":"hair","cards":[600,200,60],"bake":{"size":[1024,512]}}"#,
    },
    OpSpec {
        op: "hair_fur",
        summary: "Fur on a mesh as shells and fins, the real-time technique for short dense hair (animals, plush, moss). Makes <name>: every shell layer (copies of the surface pushed out along smooth normals, drooping with gravity) in one mesh, layer k on its own material <name>_layer<k> that alpha-tests one tiling fur texture (alpha = hair height) at cutoff (k + 0.5) / layers, so hairs taper; and <name>_fins: one quad per edge standing along the normal with a side-view hair texture (double sided), so silhouettes read as fur. UVs: the mesh's uv0 times uv_scale, else a box projection. Images <name>_shell and <name>_fin. Returns hair_fur (objects, layers, cutoffs, triangles, materials, images).",
        fields: &[
            Field::req("object", "string", "The mesh to cover (its own faces; modifiers are not applied)."),
            Field::opt("name", "string", "Name of the shells object; fins are <name>_fins. Default: <object>_fur (made unique)."),
            Field::opt("layers", "int", "Shell layers.").def("16").range(1.0, 64.0),
            Field::opt("length", "number", "Fur length (> 0).").def("0.02").above_up_to(0.0, 1e9),
            Field::opt("gravity", "number", "Droop at the tips along -Y, a fraction of the length.").def("0.3").range(0.0, 1.0),
            Field::opt("uv_scale", "number", "Texture repeats per unit of uv0 (or per scene unit without UVs; > 0).").def("4").above_up_to(0.0, 1e9),
            Field::opt("fins", "bool", "Make the fins object.").def("true"),
            Field::opt("fin_min_angle_deg", "number", "Fins only on edges whose faces meet at more than this angle (0: every edge).").def("0").range(0.0, 180.0),
            Field::opt("texture", "object", "The generated fur textures.").children(HAIR_FUR_TEXTURE_FIELDS),
        ],
        example: r#"{"op":"hair_fur","object":"ball","layers":16,"length":0.03,"texture":{"size":128,"color":[0.4,0.28,0.16]}}"#,
    },
    OpSpec {
        op: "bisect",
        summary: "Cuts the whole object along a plane (Blender's Bisect): crossing edges and faces are split on the plane. clear_inner / clear_outer delete the part behind / in front of it, and fill closes the cut with a face per loop (triangles where loops nest), tagged cap and selected. Ids stay stable; deleted faces are reported.",
        fields: &[
            OBJECT,
            Field::opt("point", "number[3]", "A point on the plane.").def("[0,0,0]"),
            Field::req("normal", "number[3]", "Plane normal (non-zero); \"outer\" is the side it points to, e.g. [0,1,0]: outer is above."),
            Field::opt("fill", "bool", "Close the cut with faces (needs exactly one of clear_inner, clear_outer).").def("false"),
            Field::opt("clear_inner", "bool", "Delete the part behind the plane (against the normal).").def("false"),
            Field::opt("clear_outer", "bool", "Delete the part in front of the plane (along the normal).").def("false"),
            Field::opt("threshold", "number", "Vertices this close to the plane count as on it (not split around).").def("0.0001").range(0.0, 1e9),
        ],
        example: r#"{"op":"bisect","object":"vase","point":[0,0.4,0],"normal":[0,1,0],"clear_outer":true,"fill":true}"#,
    },
    OpSpec {
        op: "bridge",
        summary: "Joins two open boundary loops, the holes left by deleting two face regions (faces), or two open runs of border edges (chains) with a band of faces (Blender's Bridge Edge Loops), oriented like the faces beside the first; equal loops get quads paired at the closest rotation, others triangles. cuts adds rings, which interpolation curves and profile bulges; merge welds the loops instead. Selects the band.",
        fields: &[
            OBJECT,
            Field::opt("loops", "int[2]", "A vertex id on each loop; default: the object's two open loops (an error if it has another number)."),
            Field::opt("faces", "int[]", "Instead of loops: faces forming two regions, deleted and their holes bridged (a tunnel through a box)."),
            Field::opt("chains", "int[][2]", "Instead of loops: two open runs of border edges, each as its two end vertices, or more in order to say which way round."),
            Field::opt("cuts", "int", "Rings added between the loops.").def("0").range(0.0, 64.0),
            Field::opt("twist", "int", "Extra rotation of the pairing, in vertices (fixes a twisted band; equal loops only)."),
            Field::opt("interpolation", "string", "Path of the cut rings: straight; path leaves each loop along its axis (an elbow between pipes); surface goes on along the faces beside the loops.").def("\"linear\"").enums(&["linear", "path", "surface"]),
            Field::opt("smoothness", "number", "How far path and surface curves swing out (1: circular arcs where they fit, 0: straight).").def("1").range(0.0, 100.0),
            Field::opt("profile", "number", "Grows the cut rings by this share of their size in the middle; below 0 pinches them.").def("0").range(-100.0, 100.0),
            Field::opt("profile_shape", "string", "How profile rises from the loops to the middle.").def("\"smooth\"").enums(&["smooth", "sphere", "root", "inverse_square", "sharp", "linear", "constant"]),
            Field::opt("merge", "bool", "Weld the two loops (equal vertex counts) instead of adding faces.").def("false"),
            Field::opt("merge_at", "number", "With merge: where the welded vertices go, 0 the first loop, 1 the second.").def("0.5").range(0.0, 1.0),
        ],
        example: r#"{"op":"bridge","object":"sleeve","cuts":3}"#,
    },
    OpSpec {
        op: "fill",
        summary: "Closes open boundary loops with faces (Blender's Make Face / Fill): one n-gon per loop by default, triangles (beauty: even shapes; loops inside other loops stay holes) or a fan around a new centre vertex. Corners take the UVs of the faces around. Selects the new faces.",
        fields: &[
            OBJECT,
            Field::opt("loops", "int[]", "A vertex id on each loop to fill; default: every open loop."),
            Field::opt("mode", "string", "ngon (one face per loop), triangles, or fan (triangles around a new centre vertex).").def("\"ngon\"").enums(&["ngon", "triangles", "fan"]),
            Field::opt("beauty", "bool", "With triangles: flip diagonals towards even triangles.").def("true"),
        ],
        example: r#"{"op":"fill","object":"pot","loops":[0],"mode":"triangles"}"#,
    },
    OpSpec {
        op: "grid_fill",
        summary: "Fills one open loop with a grid of quads (Blender's Grid Fill): the loop (an even number of vertices) is split into four sides of span, n/2 - span, span, n/2 - span edges and the inside is a smooth patch between them. Selects the grid.",
        fields: &[
            OBJECT,
            Field::opt("loop_vertex", "int", "A vertex id on the loop; default: the object's only open loop."),
            Field::opt("span", "int", "Quads along the first side; default a quarter of the loop (a square grid on a round hole).").at_least(1.0),
            Field::opt("offset", "int", "Shifts where the first side starts, in vertices.").def("0"),
        ],
        example: r#"{"op":"grid_fill","object":"pot","span":4}"#,
    },
    OpSpec {
        op: "dissolve",
        summary: "Removes edges or vertices and merges the faces around them (Blender's Dissolve): faces (default: the face selection) merge each connected group into one face over its outline; edges merge the faces on both sides; vertices merge each vertex's faces without it (a vertex with two edges is taken out of its faces' outlines; on an open border the border then runs past it). Selects the merged faces.",
        fields: &[
            OBJECT,
            Field::opt("faces", "int[]", "Face ids; default: the face selection. Give one of faces, edges, vertices."),
            Field::opt("edges", "int[2][]", "Edges as vertex-id pairs."),
            Field::opt("vertices", "int[]", "Vertex ids (default when the selection is vertices)."),
        ],
        example: r#"{"op":"dissolve","object":"floor","faces":[0,1,2,3]}"#,
    },
    OpSpec {
        op: "limited_dissolve",
        summary: "Merges neighbouring faces that are flat to within angle_deg and removes straight two-edge vertices (Blender's Limited Dissolve): cleans up flat areas of scans, booleans and subdivided boxes.",
        fields: &[
            OBJECT,
            Field::opt("angle_deg", "number", "Faces meeting at less than this merge; vertices within it of a straight line go.").def("5").range(0.0, 180.0),
            Field::opt("delimit", "string[]", "Borders to keep: between materials, seams, sharp edges (and flat-shaded faces), UV islands. normal is accepted and always holds.").enums(&["normal", "material", "seam", "sharp", "uv"]),
        ],
        example: r#"{"op":"limited_dissolve","object":"rock","angle_deg":5}"#,
    },
    OpSpec {
        op: "edge_slide",
        summary: "Slides an edge loop or chain along the edges beside it without changing the topology (Blender's Edge Slide): factor 0.5 goes half way to the neighbour loop, -0.5 half way to the other. UVs, colours, weights and shape keys stay in place on the surface.",
        fields: &[
            OBJECT,
            Field::opt("edges", "int[2][]", "Edges as vertex-id pairs, forming chains or loops (at most two at a vertex). Default: the selection's (a face selection's border)."),
            Field::req("factor", "number", "How far: 1 onto the neighbour loop on the positive side, -1 onto the one on the other side.").range(-1000.0, 1000.0),
            Field::opt("toward", "number[3]", "The positive side is the one towards this direction. Default: left of the first edge, seen from outside."),
            Field::opt("even", "bool", "Keep one distance to the positive neighbour loop, so the chain takes its shape (the first edge's first vertex sets the distance).").def("false"),
            Field::opt("flipped", "bool", "With even: follow the negative neighbour loop.").def("false"),
            Field::opt("clamp", "bool", "Stop at the neighbours; false slides past them.").def("true"),
            Field::opt("correct_uv", "bool", "Keep UVs, colours, weights and shape keys where they are on the surface.").def("true"),
        ],
        example: r#"{"op":"edge_slide","object":"arm","edges":[[8,9],[9,10]],"factor":0.4,"toward":[0,1,0]}"#,
    },
    OpSpec {
        op: "vertex_slide",
        summary: "Slides vertices along one of their edges (Blender's Vertex Slide). Name the edges with toward (each vertex takes its edge pointing most that way) or as [vertex, end] pairs. UVs and other data stay in place on the surface.",
        fields: &[
            OBJECT,
            Field::opt("vertices", "int[]", "Vertices to slide, with toward (default: the selection's)."),
            Field::opt("toward", "number[3]", "Direction choosing each vertex's edge."),
            Field::opt("edges", "int[2][]", "Instead of vertices and toward: [vertex, end] pairs."),
            Field::req("factor", "number", "How far along the edge: 0.5 half way, 1 its other end.").range(-1000.0, 1000.0),
            Field::opt("even", "bool", "Move all the same distance: factor times the first vertex's edge length.").def("false"),
            Field::opt("clamp", "bool", "Stay on the edges; false slides past either end.").def("true"),
            Field::opt("correct_uv", "bool", "As in edge_slide.").def("true"),
        ],
        example: r#"{"op":"vertex_slide","object":"box","vertices":[2],"toward":[0,1,0],"factor":0.25}"#,
    },
    OpSpec {
        op: "knife",
        summary: "Cuts faces along a line of points (Blender's Knife): over the surface from point to point, or with direction projected as if drawn in that view. Crossed edges are split; the line may pass through vertices, run along edges and cross itself. closed selects the faces inside. Result: edges (along the line).",
        fields: &[
            OBJECT,
            Field::req("points", "number[3][]", "The line, 2 to 65536 points (3 if closed); over the surface each is moved to the nearest surface point."),
            Field::opt("closed", "bool", "Join the last point to the first and select the faces inside (over the surface: the smaller side).").def("false"),
            Field::opt("direction", "number[3]", "Project the line along this viewing direction, e.g. [0,-1,0] from above."),
            Field::opt("through", "bool", "With direction: cut hidden and back faces too.").def("false"),
            Field::opt("ends", "string", "A line ending inside a face is trimmed back to its last crossing, extended straight on to the face's outline, or left there and joined to the outline by a helper edge.").def("\"trim\"").enums(&["trim", "extend", "join"]),
            Field::opt("threshold", "number", "Vertices and edges this close to the line are on it. Default: 5 millionths of the object's size; never less than four rounding steps of the vertices' scene coordinates (about 0.00005 at 100 from the origin, 0.015 at 30,000).").range(0.0, 1e9),
        ],
        example: r#"{"op":"knife","object":"box","points":[[-0.2,0.5,-0.2],[0.2,0.5,-0.2],[0,0.5,0.2]],"closed":true}"#,
    },
    OpSpec {
        op: "knife_project",
        summary: "Cuts an object along another object's outline seen along a direction (Blender's Knife Project): an open cutter's border, a closed one's silhouette. Selects the faces inside the outline; the cutter stays. Result: edges (along the outline).",
        fields: &[
            OBJECT,
            Field::req("cutter", "string", "The object whose outline cuts."),
            Field::req("direction", "number[3]", "Viewing direction, e.g. [0,-1,0] from above."),
            Field::opt("through", "bool", "Cut every layer, not just the visible one.").def("false"),
            Field::opt("threshold", "number", "As in knife.").range(0.0, 1e9),
        ],
        example: r#"{"op":"knife_project","object":"door","cutter":"window","direction":[0,0,-1],"through":true}"#,
    },
    OpSpec {
        op: "shade_smooth",
        summary: "Shades faces smooth (Blender's Shade Smooth): normals blend across edges, except sharp edges (mark_sharp) and the edges of flat faces. Drops custom normals. Shading is kept with the object (session, undo, glTF: export writes it, sharp edges round-trip) and is what export_glb writes by default. Result: shading {changed, flat_faces, smooth_faces, sharp_edges, custom_normals}.",
        fields: &[
            OBJECT,
            Field::opt("faces", "int[]", "Faces to shade (default: target)."),
            SHADE_TARGET,
            Field::opt("keep_sharp_edges", "bool", "Keep the sharp edges (false clears them; with faces or target only those faces' edges).").def("true"),
        ],
        example: r#"{"op":"shade_smooth","object":"box"}"#,
    },
    OpSpec {
        op: "shade_flat",
        summary: "Shades faces flat (Blender's Shade Flat): each face shows its own normal. With faces, an object without shading first marks its auto-smooth hard edges sharp, so the other faces keep their look. Drops custom normals. Result: shading.",
        fields: &[
            OBJECT,
            Field::opt("faces", "int[]", "Faces to shade (default: target)."),
            SHADE_TARGET,
        ],
        example: r#"{"op":"shade_flat","object":"box","target":"selection"}"#,
    },
    OpSpec {
        op: "shade_auto_smooth",
        summary: "Auto smooth by angle (Blender's Shade Smooth by Angle): every face smooth, and edges whose faces meet at more than angle_deg marked sharp (open borders never). Drops custom normals. A later edit does not re-mark: run it again. Result: shading (changed = edges newly marked).",
        fields: &[
            OBJECT,
            Field::opt("angle_deg", "number", "Threshold in degrees.").def("30").range(0.0, 180.0),
            Field::opt("keep_sharp_edges", "bool", "Keep sharp edges already marked (false clears them first).").def("true"),
        ],
        example: r#"{"op":"shade_auto_smooth","object":"box","angle_deg":30}"#,
    },
    OpSpec {
        op: "mark_sharp",
        summary: "Marks edges sharp: smoothing, auto smooth, weighted_normals (keep_sharp) and export never blend across them. They stay with the object (session, undo, glTF round trip) and follow their edges through edits (after a rebuild, by position; a warning counts the edges lost). An object without shading shows auto smooth at 30 degrees: the first change also marks those hard edges sharp, so only the asked edges change look; a no-op leaves no state. Give one of edges, select, from_seams or angle_deg; none: the border of the selected faces or the edges between selected vertices. Custom normals still win (a warning says so); an import's plain normals are dropped and recomputed. Result: shading.",
        fields: &[
            OBJECT,
            Field::opt("edges", "int[2][]", "Edges, each as two vertex ids."),
            Field::opt("select", "edge_selector", "Edges by rule, e.g. {\"sharper_than_deg\":30}; see \"edge_selector\"."),
            Field::opt("from_seams", "bool", "The object's marked UV seams.").def("false"),
            Field::opt("angle_deg", "number", "Edges whose faces meet at more than this many degrees.").range(0.0, 180.0),
            Field::opt("clear", "bool", "Clear instead of mark.").def("false"),
        ],
        example: r#"{"op":"mark_sharp","object":"box","angle_deg":30}"#,
    },
    OpSpec {
        op: "clear_sharp",
        summary: "Clears sharp edges: all, or edges / select / from_seams / angle_deg as in mark_sharp; none: the selection's edges. Result: shading.",
        fields: &[
            OBJECT,
            Field::opt("edges", "int[2][]", "Edges, each as two vertex ids."),
            Field::opt("select", "edge_selector", "Edges by rule; see \"edge_selector\"."),
            Field::opt("from_seams", "bool", "The object's marked UV seams.").def("false"),
            Field::opt("angle_deg", "number", "Edges whose faces meet at more than this many degrees.").range(0.0, 180.0),
            Field::opt("all", "bool", "Every sharp edge.").def("false"),
        ],
        example: r#"{"op":"clear_sharp","object":"box","all":true}"#,
    },
    OpSpec {
        op: "weighted_normals",
        summary: "Weighted normals (Blender's Weighted Normal modifier, applied): each corner's normal mixes the faces around its vertex, weighted by face area, corner angle or both, so large flat faces stay flat on bevelled hard-surface models. Faces are ranked by value; with weight w a face of rank r weighs value * f^r (f = 50/w up to 50, then min(50/w, 2/(w-50))). Stored as custom normals (exported as they are). Result: shading (changed = corners set).",
        fields: &[
            OBJECT,
            Field::opt("mode", "string", "What the weight grows with.").def("\"face_area\"").enums(&["face_area", "corner_angle", "face_area_angle"]),
            Field::opt("weight", "int", "50 weighs by value alone; higher favours large faces/angles, lower small ones.").def("50").range(1.0, 100.0),
            Field::opt("threshold", "number", "Values closer than this to their rank's first value share its rank.").def("0.01").at_least(0.0),
            Field::opt("keep_sharp", "bool", "Do not blend across sharp edges and flat faces.").def("false"),
            Field::opt("faces", "int[]", "Faces whose corners get the normals (default: target)."),
            SHADE_TARGET,
        ],
        example: r#"{"op":"weighted_normals","object":"box","mode":"face_area","weight":50,"keep_sharp":true}"#,
    },
    OpSpec {
        op: "recalculate_normals",
        summary: "Makes face winding consistent and points each connected region outwards (Blender's Recalculate Outside; inside: true for Inside). Closed and open meshes: outwards = positive volume about the region's centre; a flat region keeps the winding of its first face (lowest id). Faces cut apart by inconsistent winding (on import or a partial flip) are joined again where two open borders coincide and their winding conflicts; shells that only touch stay separate. Renumbers when a face turns; dropped degenerate faces are warned. Result: shading with flipped and regions.",
        fields: &[
            OBJECT,
            Field::opt("inside", "bool", "Point inwards instead.").def("false"),
            Field::opt("faces", "int[]", "Faces to fix (default: target)."),
            SHADE_TARGET,
        ],
        example: r#"{"op":"recalculate_normals","object":"box"}"#,
    },
    OpSpec {
        op: "flip_normals",
        summary: "Reverses face winding (Blender's Flip Normals); custom normals turn with their faces. Flipping part of a mesh cuts it where the winding disagrees (recalculate_normals joins it again). Renumbers, unless every face turns. Result: shading with flipped.",
        fields: &[
            OBJECT,
            Field::opt("faces", "int[]", "Faces to flip (default: target)."),
            SHADE_TARGET,
        ],
        example: r#"{"op":"flip_normals","object":"box","target":"selection"}"#,
    },
    OpSpec {
        op: "set_normals",
        summary: "Sets custom normals on face corners, exported as they are: direction (one vector), or from_object (per corner, the other object's shading on its nearest face, interpolated, its hard edges kept: Blender's Data Transfer, custom normals, nearest face interpolated). clear: true removes them (back to the shading). Other corners keep what they showed. Geometry edits drop custom normals. Result: shading (changed = corners set).",
        fields: &[
            OBJECT,
            Field::opt("direction", "number[3]", "Direction for every corner of the faces (normalised)."),
            Field::opt("from_object", "string", "Copy the normals of this object's nearest surface (its modifiers applied)."),
            Field::opt("clear", "bool", "Remove every custom normal.").def("false"),
            Field::opt("faces", "int[]", "Faces whose corners get the normals (default: target)."),
            SHADE_TARGET,
        ],
        example: r#"{"op":"set_normals","object":"leaves","from_object":"dome"}"#,
    },
    OpSpec {
        op: "smooth",
        summary: "Moves vertices towards the mean of their neighbours (Blender's Smooth Vertices): the given vertices, the vertices of faces, else the selection's, else all.",
        fields: &[
            OBJECT,
            Field::opt("vertices", "int[]", "Vertex ids to move (not with faces)."),
            Field::opt("faces", "int[]", "Move the vertices of these faces."),
            Field::opt("factor", "number", "Share of the way to the neighbour mean per pass.").def("0.5").range(0.0, 1.0),
            Field::opt("repeat", "int", "Passes.").def("1").range(1.0, 1000.0),
            Field::opt("axes", "string", "Axes that may change, letters from xyz.").def("\"xyz\""),
            Field::opt("preserve_volume", "bool", "Scale the moved part back to the volume it had (like Laplacian Smooth's Preserve Volume).").def("false"),
            Field::opt("pin_boundary", "bool", "Keep open-border vertices in place.").def("false"),
            Field::opt("taubin", "bool", "Taubin lambda/mu: each pass smooths, then steps back by mu = 1/(0.1 - 1/factor), so noise goes without shrinking.").def("false"),
        ],
        example: r#"{"op":"smooth","object":"pebble","factor":0.5,"repeat":10,"taubin":true}"#,
    },
    OpSpec {
        op: "separate",
        summary: "Moves faces into new objects (Blender's Separate). The object keeps the rest; new objects are named after it (rock.1, rock.2, ...) and keep its skeleton and weights.",
        fields: &[
            OBJECT,
            Field::opt("by", "string", "selected: the given or selected faces become one object; loose: every connected part but the first; material: every material but the lowest.").def("\"selected\"").enums(&["selected", "loose", "material"]),
            Field::opt("faces", "int[]", "by selected: face ids (default: the face selection)."),
            Field::opt("name", "string", "Base name of the new objects (default: the object's name)."),
        ],
        example: r#"{"op":"separate","object":"tyre","by":"loose"}"#,
    },
    OpSpec {
        op: "triangulate",
        summary: "Splits faces with more than three corners into triangles: the given faces, else the selection, else all. UVs, colours, weights and seams carry over.",
        fields: &[
            OBJECT,
            Field::opt("faces", "int[]", "Face ids."),
            Field::opt("quad_method", "string", "Quads: beauty (larger smallest angle), fixed (corner 0-2), fixed_alternate (1-3), shortest_diagonal, longest_diagonal.").def("\"beauty\"").enums(&["beauty", "fixed", "fixed_alternate", "shortest_diagonal", "longest_diagonal"]),
            Field::opt("ngon_method", "string", "Larger polygons: beauty (ear clipping, then flips to wider angles) or clip (ear clipping).").def("\"beauty\"").enums(&["beauty", "clip"]),
        ],
        example: r#"{"op":"triangulate","object":"post","quad_method":"shortest_diagonal"}"#,
    },
    OpSpec {
        op: "tris_to_quads",
        summary: "Joins pairs of neighbouring triangles into quads, flattest and squarest first (Blender's Tris to Quads): the given faces, else the selection, else all.",
        fields: &[
            OBJECT,
            Field::opt("faces", "int[]", "Face ids."),
            Field::opt("face_threshold_deg", "number", "Largest angle between the two normals.").def("40").range(0.0, 180.0),
            Field::opt("shape_threshold_deg", "number", "Largest quad corner deviation from 90 degrees.").def("40").range(0.0, 180.0),
            Field::opt("seams", "bool", "Do not join across UV seams.").def("true"),
            Field::opt("sharp", "bool", "Do not join across hard shading edges: sharp edges, flat next to smooth faces, hard edges of stored normals.").def("true"),
            Field::opt("materials", "bool", "Do not join faces of different materials.").def("true"),
            Field::opt("uvs", "bool", "Do not join where uv0 differs across the edge.").def("false"),
            Field::opt("colors", "bool", "Do not join where vertex colours differ across the edge.").def("false"),
        ],
        example: r#"{"op":"tris_to_quads","object":"post","face_threshold_deg":20}"#,
    },
    OpSpec {
        op: "symmetrize",
        summary: "Cuts the object at a plane, drops one half and replaces it with a mirror copy of the other, welded at the plane (Blender's Symmetrize).",
        fields: &[
            OBJECT,
            Field::opt("axis", "string", "Plane normal.").def("\"x\"").enums(&["x", "y", "z"]),
            Field::opt("keep", "string", "Half kept and copied: negative copies -X onto +X (Blender's default).").def("\"negative\"").enums(&["negative", "positive"]),
            Field::opt("offset", "number", "Plane position along the axis.").def("0"),
            Field::opt("merge_distance", "number", "Vertices this close to the plane snap onto it and weld.").def("0.0001").at_least(0.0),
        ],
        example: r#"{"op":"symmetrize","object":"pebble","axis":"x","keep":"positive"}"#,
    },
    OpSpec {
        op: "convex_hull",
        summary: "Exact convex hull of the given vertices, the vertices of faces, the selection's, else all. Replaces the faces made only of those vertices, or with name goes into a new object.",
        fields: &[
            OBJECT,
            Field::opt("vertices", "int[]", "Vertex ids (at least 4, not all in one plane)."),
            Field::opt("faces", "int[]", "Use the vertices of these faces."),
            Field::opt("name", "string", "New object for the hull (must be new); the source stays."),
            Field::opt("join_triangles", "bool", "Join flat neighbouring triangles into quads, as Blender does.").def("true"),
            Field::opt("face_threshold_deg", "number", "Joining: largest angle between normals.").def("40").range(0.0, 180.0),
            Field::opt("shape_threshold_deg", "number", "Joining: largest corner deviation from 90 degrees.").def("40").range(0.0, 180.0),
        ],
        example: r#"{"op":"convex_hull","object":"tyre","name":"tyre_collider"}"#,
    },
    OpSpec {
        op: "remesh",
        summary: "Rebuilds the object as an even grid of quads over the same volume, always closed and manifold (the voxel method, Blender's Voxel Remesh). Overlapping and self-intersecting parts become their union; holes are closed by a fan to their centre; a sheet without volume is refused (solidify it first). Vertex colours, weights, shape keys, materials and tags carry over; UVs do not.",
        fields: &[
            OBJECT,
            Field::req("voxel_size", "number", "Voxel edge length, about the new quads' edge length. Parts thinner than it can break up.").positive(),
            Field::opt("adaptivity", "number", "Simplify flat areas into triangles, with up to this many voxels of error (a part only a few voxels across can shrink to a few triangles); 0 keeps the quads.").def("0").range(0.0, 1.0),
            Field::opt("project", "bool", "Move the new vertices onto the old surface.").def("false"),
        ],
        example: r#"{"op":"remesh","object":"statue","voxel_size":0.05,"project":true}"#,
    },
    OpSpec {
        op: "skin_mesh",
        summary: "Creates a mesh of square tubes around a skeleton of points and edges, with clean closed joints (Blender's Skin modifier); subdivide it for a smooth creature. With skeleton it also comes rigged.",
        fields: &[
            Field::req("points", "number[3][]", "Skeleton points [[x,y,z],...]."),
            Field::opt("edges", "int[2][]", "Edges, each [a, b] point indices (default: a chain through the points in order)."),
            Field::opt("radius", "number", "Half the tube's width.").def("0.25").positive(),
            Field::opt("radii", "number[]", "One radius per point, instead of radius."),
            Field::opt("even", "bool", "Cut the tubes into about square faces; false: one long face per side and edge.").def("true"),
            Field::opt("skeleton", "string", "Also create this skeleton, a joint point_<i> per point, and weight the mesh to it."),
            Field::opt("name", "string", "Object name (default skin)."),
        ],
        example: r#"{"op":"skin_mesh","name":"critter","points":[[0,0,0],[0,1,0],[0.6,1.6,0],[-0.6,1.6,0]],"edges":[[0,1],[1,2],[1,3]],"radius":0.15}"#,
    },
    OpSpec {
        op: "spin",
        summary: "Sweeps faces around an axis in steps, building walls from their border and moving them to the end (Blender's Spin). A loose profile gets a start cap; a full turn joins up; vertices on the axis are not copied.",
        fields: &[
            OBJECT,
            Field::opt("faces", "int[]", "Face ids (default: the face selection, else all)."),
            Field::opt("axis", "number[3]", "Axis direction.").def("[0,1,0]"),
            Field::opt("center", "number[3]", "A point on the axis.").def("[0,0,0]"),
            Field::opt("angle_deg", "number", "Sweep angle, not 0; the sign gives the direction (right hand about axis; Blender's spin turns the other way for the same sign).").def("360").range(-3600.0, 3600.0),
            Field::opt("steps", "int", "Steps.").def("12").range(1.0, 4096.0),
            Field::opt("merge", "bool", "A loose full turn joins its last step to the first.").def("true"),
        ],
        example: r#"{"op":"spin","object":"slice","axis":[1,0,0],"center":[0,0,-2],"angle_deg":180,"steps":16}"#,
    },
    OpSpec {
        op: "screw",
        summary: "Spin that also moves along the axis: offset per turn, over turns (Blender's Screw). Springs, threads and spiral stairs.",
        fields: &[
            OBJECT,
            Field::req("offset", "number", "Distance along the axis per turn."),
            Field::opt("faces", "int[]", "Face ids (default: the face selection, else all)."),
            Field::opt("axis", "number[3]", "Axis direction.").def("[0,1,0]"),
            Field::opt("center", "number[3]", "A point on the axis.").def("[0,0,0]"),
            Field::opt("turns", "number", "Turns; negative turns the other way.").def("1").range(-100.0, 100.0),
            Field::opt("steps", "int", "Steps per turn (at most 4096 in all).").def("12").range(1.0, 4096.0),
        ],
        example: r#"{"op":"screw","object":"coil","offset":0.3,"axis":[0,0,1],"center":[-0.5,0,0],"turns":4,"steps":16}"#,
    },
    OpSpec {
        op: "parent",
        summary: "Makes objects children of another object (mesh, empty, camera or light): they follow its transforms, and export_glb writes them under its node. Cycles are refused.",
        fields: &[
            Field::req("objects", "string | string[]", "Child object(s)."),
            Field::req("to", "string", "The parent object."),
            Field::opt("keep_world", "bool", "true: the children stay where they are. false: their transform is read in the parent's space instead, so they move.").def("true"),
        ],
        example: r#"{"op":"parent","objects":["wheel_l","wheel_r"],"to":"cart"}"#,
    },
    OpSpec {
        op: "unparent",
        summary: "Clears the parent of objects.",
        fields: &[
            Field::req("objects", "string | string[]", "Child object(s)."),
            Field::opt("keep_world", "bool", "true: they stay where they are. false: their local transform becomes the scene one, so they move.").def("true"),
        ],
        example: r#"{"op":"unparent","objects":"wheel_l"}"#,
    },
    OpSpec {
        op: "add_empty",
        summary: "Adds an empty: a named transform without geometry, to group and pivot other objects (parent them to it).",
        fields: &[
            Field::opt("name", "string", "New object name. Default: empty, made unique."),
            Field::opt("translate", "number[3]", "Position.").def("[0,0,0]"),
            Field::opt("rotate_deg", "number[3]", "Rotation, Euler degrees X then Y then Z.").def("[0,0,0]"),
            Field::opt("scale", "number | number[3]", "Scale.").def("1"),
            Field::opt("parent", "string", "Parent object; the transform is then relative to it."),
        ],
        example: r#"{"op":"add_empty","name":"cart","translate":[0,0.5,0]}"#,
    },
    OpSpec {
        op: "set_transform",
        summary: "Sets an object's transform; its geometry, its children and the skeletons of skinned ones move with it. Parts left out keep their value. (transform moves by an amount; this sets the result.) query include [\"transform\"] reads it.",
        fields: &[
            OBJECT,
            Field::opt("translate", "number[3]", "Position."),
            Field::opt("rotate_deg", "number[3]", "Rotation, Euler degrees X then Y then Z."),
            Field::opt("scale", "number | number[3]", "Scale (not 0)."),
            Field::opt("quaternion", "number[4]", "Rotation as a quaternion, instead of rotate_deg."),
            Field::opt("space", "string", "local: relative to the parent (the scene without one); world: in the scene.").def("\"local\"").enums(&["local", "world"]),
        ],
        example: r#"{"op":"set_transform","object":"cart","translate":[2,0,0],"rotate_deg":[0,90,0]}"#,
    },
    OpSpec {
        op: "set_origin",
        summary: "Moves an object's origin (the zero of its transform and its glTF node) without moving its geometry or its children.",
        fields: &[
            OBJECT,
            Field::req("to", "string | number[3]", "A point in the scene, or centroid (mean of the vertices), bbox_center, bottom (centre of the box's underside) or world (0, 0, 0).").enums(&["centroid", "bbox_center", "bottom", "world"]),
            Field::opt("reset_axes", "bool", "Also set the rotation and scale to none, keeping the geometry in place (Blender's apply rotation and scale).").def("false"),
        ],
        example: r#"{"op":"set_origin","object":"box","to":"bottom"}"#,
    },
    OpSpec {
        op: "collection",
        summary: "Puts objects in a named collection, or takes them out. An object can be in several; a collection exists while it has objects. Kept in glTF node extras.",
        fields: &[
            Field::req("name", "string", "Collection name."),
            Field::req("objects", "string | string[]", "Object(s); \"*\" for all."),
            Field::opt("action", "string", "add or remove.").def("\"add\"").enums(&["add", "remove"]),
        ],
        example: r#"{"op":"collection","name":"props","objects":["box","tri"]}"#,
    },
    OpSpec {
        op: "make_single_user",
        summary: "Gives linked duplicates or scatter instances an ordinary mesh of their own (instances become one mesh with every copy).",
        fields: &[Field::req("objects", "string | string[]", "Object(s); \"*\" for all.")],
        example: r#"{"op":"make_single_user","objects":"rocks"}"#,
    },
    OpSpec {
        op: "set_linked_edit",
        summary: "Sets what an edit of a linked duplicate does, for every object that shares its mesh.",
        fields: &[
            Field::req("object", "string", "Any object that shares the mesh."),
            Field::req("on_edit", "string", "all: every object sharing the mesh changes; single_user: the edited one gets a mesh of its own.").enums(&["all", "single_user"]),
        ],
        example: r#"{"op":"set_linked_edit","object":"chair.1","on_edit":"single_user"}"#,
    },
    OpSpec {
        op: "scatter",
        summary: "Scatters copies of objects over a surface (like Blender's Distribute Points on Faces + Instance on Points): random by area, or Poisson-disk with min_distance; seeded and deterministic. The result is an object of instances whose mesh is stored once (one per source, name/source, with several), or one real mesh. Copies stand on their source's origin with +Y up (see set_origin). Returns instances, the number of copies.",
        fields: &[
            Field::req("objects", "string | string[]", "Object(s) to copy; with several, each point picks one."),
            Field::req("on", "string", "Surface object."),
            Field::opt("weights", "number[]", "Chance of each object, in order. Default: equal."),
            Field::opt("name", "string", "Name of the result. Default: scatter, made unique."),
            Field::opt("count", "int", "How many copies (before min_distance).").range(0.0, 4294967295.0),
            Field::opt("density", "number", "Copies per square unit of (masked) surface, instead of count.").positive(),
            Field::opt("min_distance", "number", "No two copies closer than this (Poisson-disk; fewer than count may remain). Alone, it fills the surface.").range(0.0, 1e9),
            Field::opt("seed", "int", "Random seed.").def("0").range(0.0, 4294967295.0),
            Field::opt("faces", "int[]", "Only on these faces of the surface."),
            Field::opt("tag", "string", "Only on faces carrying this tag (top, side, cap, ... or a user tag)."),
            Field::opt("selected", "bool", "Only on the surface's selected faces.").def("false"),
            Field::opt("vertex_group", "string", "Density weight per vertex (0..1): a vertex float layer of this name, or a bone of the surface's skeleton."),
            Field::opt("align_normal", "number", "Turns each copy's +Y to the surface normal: 0 keeps it upright, 1 stands it on the surface.").def("1").range(0.0, 1.0),
            Field::opt("spin_deg", "number[2]", "Random turn about the copy's own up axis, degrees [min, max].").def("[0,360]"),
            Field::opt("tilt_deg", "number[2]", "Random tilt away from the up axis, degrees [min, max].").def("[0,0]"),
            Field::opt("scale", "number[2]", "Random uniform scale [min, max].").def("[1,1]"),
            Field::opt("offset", "number", "Moves each copy along its up axis (negative: sunk in).").def("0"),
            Field::opt("output", "string", "instances (stored once; export_glb writes plain nodes, or a table with instancing gpu) or mesh (one real mesh).").def("\"instances\"").enums(&["instances", "mesh"]),
        ],
        example: r#"{"op":"scatter","objects":["rock","bush"],"on":"ground","name":"plants","density":4,"min_distance":0.3,"scale":[0.7,1.2]}"#,
    },
    OpSpec {
        op: "set_camera",
        summary: "Adds a camera or changes one (parts left out keep their value). It looks along its -Z axis; look_at aims it. Kept in glTF.",
        fields: &[
            Field::opt("name", "string", "An existing camera is changed, a new name adds one.").def("\"camera\""),
            Field::opt("projection", "string", "Projection.").def("\"perspective\"").enums(&["perspective", "orthographic"]),
            Field::opt("fov_deg", "number", "Perspective: vertical field of view, over 0 and under 180.").def("50").range(0.0, 180.0),
            Field::opt("height", "number", "Orthographic: height of the view.").def("5").positive(),
            Field::opt("aspect", "number", "Width over height. Default: the viewer's (16:9 for orthographic).").positive(),
            Field::opt("near", "number", "Near plane.").def("0.1").range(0.0, 1e9),
            Field::opt("far", "number", "Far plane, over near.").def("1000").positive(),
            Field::opt("translate", "number[3]", "Position in the scene."),
            Field::opt("rotate_deg", "number[3]", "Rotation, Euler degrees X then Y then Z."),
            Field::opt("look_at", "number[3]", "Point to look at, instead of rotate_deg."),
        ],
        example: r#"{"op":"set_camera","name":"shot","translate":[3,2,4],"look_at":[0,0.5,0],"fov_deg":40}"#,
    },
    OpSpec {
        op: "set_light",
        summary: "Adds a light or changes one (parts left out keep their value). A sun or spot shines along its -Z axis; look_at aims it. Written to glTF as KHR_lights_punctual.",
        fields: &[
            Field::opt("name", "string", "An existing light is changed, a new name adds one.").def("\"light\""),
            Field::opt("kind", "string", "sun (parallel), point or spot.").def("\"point\"").enums(&["sun", "point", "spot"]),
            Field::opt("color", "number[3]", "Linear RGB, 0 to 1.").def("[1,1,1]").range(0.0, 1.0),
            Field::opt("intensity", "number", "sun: lux (default 3); point and spot: candela (default 100).").range(0.0, 1e9),
            Field::opt("range", "number", "point, spot: distance where the light ends. Default: no end.").positive(),
            Field::opt("angle_deg", "number", "spot: full cone angle, over 0 up to 180.").def("45").range(0.0, 180.0),
            Field::opt("blend", "number", "spot: soft part of the cone, 0 (hard edge) to 1.").def("0.15").range(0.0, 1.0),
            Field::opt("translate", "number[3]", "Position in the scene."),
            Field::opt("rotate_deg", "number[3]", "Rotation, Euler degrees X then Y then Z."),
            Field::opt("look_at", "number[3]", "Point to shine at, instead of rotate_deg."),
        ],
        example: r#"{"op":"set_light","name":"lamp","kind":"spot","translate":[0,3,0],"look_at":[0,0,0],"intensity":300}"#,
    },
    OpSpec {
        op: "export_obj",
        summary: "Exports objects (default all) as Wavefront OBJ, polygons kept, with UVs, normals and face tags as groups; returned base64 in file_base64 (size in file_bytes), and the material library in mtl_base64 when a face has a material (save it as mtl_name beside the OBJ).",
        fields: &[
            FILE_OBJECTS,
            FILE_MODIFIERS,
            FILE_NORMALS,
            FILE_ANGLE,
            FILE_Z_UP,
            Field::opt("path", "string", "Where to write the file. The core echoes it; the meshforge CLI writes the OBJ there and the MTL beside it (and drops the base64)."),
            FILE_HIDDEN,
        ],
        example: r#"{"op":"export_obj","objects":["box"],"path":"out/box.obj"}"#,
    },
    OpSpec {
        op: "export_ply",
        summary: "Exports objects (default all) as one PLY, polygons kept, with normals, UVs and vertex colours; returned base64 in file_base64, size in file_bytes.",
        fields: &[
            FILE_OBJECTS,
            FILE_MODIFIERS,
            FILE_NORMALS,
            FILE_ANGLE,
            Field::opt("format", "string", "binary (little-endian) or ascii.").def("\"binary\"").enums(&["binary", "ascii"]),
            FILE_Z_UP,
            FILE_PATH,
            FILE_HIDDEN,
        ],
        example: r#"{"op":"export_ply","objects":["box"],"format":"ascii","path":"out/box.ply"}"#,
    },
    OpSpec {
        op: "import_ply",
        summary: "Imports a PLY file (ASCII or binary of either byte order) given as base64: one object with its normals, UVs and vertex colours.",
        fields: &[
            Field::req("data", "base64", "The file bytes."),
            Field::opt("name", "string", "Object name. Default: ply, made unique."),
            Field::opt("z_up", "bool", "The file is Z-up (Blender's default for PLY).").def("false"),
        ],
        example: r#"{"op":"import_ply","data":"cGx5CmZvcm1hdCBhc2NpaSAxLjAK...","name":"scan"}"#,
    },
    OpSpec {
        op: "export_3mf",
        summary: "Exports objects (default all) as a 3MF package for 3D printing: Z-up millimetres, one 3MF object each, base colours; returned base64 in file_base64, size in file_bytes. Warns about meshes that are not closed.",
        fields: &[
            FILE_OBJECTS,
            FILE_MODIFIERS,
            Field::opt("mm_per_unit", "number", "Millimetres per scene unit (1000: 1 unit is 1 metre).").def("1000").positive(),
            FILE_PATH,
            FILE_HIDDEN,
        ],
        example: r#"{"op":"export_3mf","objects":["box"],"mm_per_unit":10,"path":"out/box.3mf"}"#,
    },
];

/// One key of the `select` selector.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SelectorKey {
    /// The key.
    pub key: &'static str,
    /// Type of its value.
    pub ty: &'static str,
    /// What it selects.
    pub doc: &'static str,
    /// Extra keys that may accompany it.
    pub options: &'static [Field],
    /// A complete `select` value using it (JSON text).
    pub example: &'static str,
}

const DOMAIN: Field = Field::opt("domain", "string", "Select faces or vertices.")
    .def("\"faces\"")
    .enums(&["faces", "vertices"]);

/// The keys of the `select` field: give exactly one of them (plus its
/// options).
pub const SELECTOR_KEYS: &[SelectorKey] = &[
    SelectorKey {
        key: "all",
        ty: "bool",
        doc: "Every face (or vertex, with domain). Must be true.",
        options: &[DOMAIN],
        example: r#"{"all":true}"#,
    },
    SelectorKey {
        key: "none",
        ty: "bool",
        doc: "Clears the selection. Must be true.",
        options: &[],
        example: r#"{"none":true}"#,
    },
    SelectorKey {
        key: "invert",
        ty: "bool",
        doc: "Everything not selected now, in the same domain. Must be true.",
        options: &[],
        example: r#"{"invert":true}"#,
    },
    SelectorKey {
        key: "faces_facing",
        ty: "number[3]",
        doc: "Faces whose normal is within within_deg degrees of this direction ([0,1,0] = up; Y is up; need not be unit length, must be non-zero).",
        options: &[Field::opt("within_deg", "number", "Cone half-angle in degrees.")
            .def("10")
            .at_least(0.0)],
        example: r#"{"faces_facing":[0,1,0],"within_deg":10}"#,
    },
    SelectorKey {
        key: "in_box",
        ty: "{\"min\":number[3],\"max\":number[3]}",
        doc: "Faces whose centroid, or vertices (domain vertices) whose position, lies inside the axis-aligned box.",
        options: &[DOMAIN],
        example: r#"{"in_box":{"min":[-1,0.4,-1],"max":[1,1,1]},"domain":"vertices"}"#,
    },
    SelectorKey {
        key: "grow",
        ty: "int",
        doc: "Grows the current selection by n rings (faces sharing a vertex / neighbouring vertices).",
        options: &[],
        example: r#"{"grow":1}"#,
    },
    SelectorKey {
        key: "shrink",
        ty: "int",
        doc: "Shrinks the current selection by n rings.",
        options: &[],
        example: r#"{"shrink":1}"#,
    },
    SelectorKey {
        key: "faces",
        ty: "int[]",
        doc: "These face ids.",
        options: &[],
        example: r#"{"faces":[0,1]}"#,
    },
    SelectorKey {
        key: "vertices",
        ty: "int[]",
        doc: "These vertex ids (a vertex selection).",
        options: &[],
        example: r#"{"vertices":[0,1,2]}"#,
    },
    SelectorKey {
        key: "tag",
        ty: "string",
        doc: "Faces carrying this tag. Built-in tags: top, bottom, side, cap, front, back, left, right (primitives), extruded / extrude_wall (extrude caps / side walls), inset / inset_wall, bevel, cut_wall (faces a boolean difference or intersection took from the cutter), inner / cap_start / cap_end (revolve, loft, sweep; helix tubes get side / cap_start / cap_end, thread rods side / top / bottom). Tags follow their faces through every edit; query lists the tags an object has.",
        options: &[],
        example: r#"{"tag":"top"}"#,
    },
];

const WITHIN_DEG: Field = Field::opt("within_deg", "number", "Tolerance in degrees.")
    .def("10")
    .range(0.0, 90.0);

/// The keys of an edge selector (`bevel`'s `select`): give exactly one of
/// `sharper_than_deg`, `all` or `edges` (plus that rule's options).
pub const EDGE_SELECTOR_KEYS: &[SelectorKey] = &[
    SelectorKey {
        key: "sharper_than_deg",
        ty: "number",
        doc: "Edges whose two faces meet at more than this many degrees (0..=180).",
        options: &[],
        example: r#"{"sharper_than_deg":30}"#,
    },
    SelectorKey {
        key: "all",
        ty: "bool",
        doc: "Every edge. Must be true.",
        options: &[],
        example: r#"{"all":true}"#,
    },
    SelectorKey {
        key: "edges",
        ty: "string",
        doc: "A rule: border (edges with exactly one side in the face region of, a face selector, open boundary edges of the region included; default: the current face selection), between (edges with a face of selector a on one side and of selector b on the other, the two sides differing), vertical (within within_deg of the Y axis), horizontal (within within_deg of the XZ plane), boundary (open edges with one face).",
        options: &[
            Field::opt("of", "selector", "border: the face region (a selector, e.g. {\"tag\":\"top\"}). Default: the current face selection."),
            Field::opt("a", "selector", "between: one side's faces."),
            Field::opt("b", "selector", "between: the other side's faces."),
            WITHIN_DEG,
        ],
        example: r#"{"edges":"border","of":{"tag":"top"}}"#,
    },
];

/// The values of an edge selector's `edges` key.
pub const EDGE_RULES: &[&str] = &["border", "between", "vertical", "horizontal", "boundary"];

/// One modifier type of the stack (`add_modifier` etc.).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModifierSpec {
    /// The `"type"` tag.
    pub ty: &'static str,
    /// What it does.
    pub summary: &'static str,
    /// Its parameters (besides `type` and the common `enabled`).
    pub fields: &'static [Field],
    /// A complete modifier object (JSON text).
    pub example: &'static str,
}

/// Every built-in modifier type.
pub const MODIFIER_TYPES: &[ModifierSpec] = &[
    ModifierSpec {
        ty: "subdivide",
        summary: "Catmull-Clark subdivision.",
        fields: &[Field::opt("levels", "int", "Levels.")
            .def("1")
            .range(1.0, 4.0)],
        example: r#"{"type":"subdivide","levels":2}"#,
    },
    ModifierSpec {
        ty: "mirror",
        summary: "Mirror across the plane through the origin normal to axis, welding on the plane.",
        fields: &[
            Field::req("axis", "string", "Mirror axis.").enums(&["x", "y", "z"]),
            Field::opt("merge_distance", "number", "Weld distance on the plane.")
                .def("0.0001")
                .at_least(0.0),
        ],
        example: r#"{"type":"mirror","axis":"x"}"#,
    },
    ModifierSpec {
        ty: "bevel",
        summary: "Bevel of the edges sharper than angle_deg (every edge when absent).",
        fields: &[
            Field::req("width", "number", "Width, measured per width_mode.").range(0.0, 1e6),
            Field::opt("segments", "int", "Profile segments.")
                .def("1")
                .range(1.0, 256.0),
            Field::opt("profile", "number", "Profile shape (0.5 circular).")
                .def("0.5")
                .above_up_to(0.0, 1.0),
            Field::opt(
                "angle_deg",
                "number",
                "Only edges whose faces meet at more than this many degrees. Default: every edge.",
            )
            .range(0.0, 180.0),
            Field::opt("width_mode", "string", "How width is measured.")
                .def("\"offset\"")
                .enums(&["offset", "width", "depth", "percent"]),
            Field::opt("clamp", "bool", "Limit the width so bevels do not overlap.").def("true"),
            Field::opt(
                "harden_normals",
                "bool",
                "Custom normals that keep flat faces flat.",
            )
            .def("false"),
        ],
        example: r#"{"type":"bevel","width":0.02,"segments":3,"angle_deg":30}"#,
    },
    ModifierSpec {
        ty: "merge",
        summary: "Weld vertices closer than distance.",
        fields: &[Field::req("distance", "number", "Weld distance.").positive()],
        example: r#"{"type":"merge","distance":0.0001}"#,
    },
    ModifierSpec {
        ty: "transform",
        summary: "Scale, then rotate (Euler X, Y, Z degrees), then translate, about the origin.",
        fields: &[
            Field::opt("translate", "number[3]", "Translation.").def("[0,0,0]"),
            Field::opt(
                "rotate_deg",
                "number[3]",
                "Rotation in degrees, X then Y then Z.",
            )
            .def("[0,0,0]"),
            Field::opt("scale", "number[3]", "Per-axis scale.").def("[1,1,1]"),
        ],
        example: r#"{"type":"transform","translate":[0,1,0]}"#,
    },
    ModifierSpec {
        ty: "array",
        summary: "Repeated copies: linear (offset) or radial (axis, angle_deg, center).",
        fields: &[
            Field::req("count", "int", "Copies including the original.").range(1.0, 10000.0),
            Field::opt(
                "offset",
                "number[3]",
                "Linear: translation between copies (default [1,0,0] without axis).",
            ),
            Field::opt(
                "axis",
                "string | number[3]",
                "Radial: rotation axis, a name or a direction.",
            )
            .enums(&["x", "y", "z"]),
            Field::opt("angle_deg", "number", "Radial: total angle (default 360)."),
            Field::opt(
                "center",
                "number[3]",
                "Radial: a point on the axis (default origin).",
            ),
            Field::opt(
                "merge_distance",
                "number",
                "Weld coincident vertices of neighbouring copies (0 = off).",
            )
            .def("0")
            .at_least(0.0),
            Field::opt(
                "rotate_copies",
                "bool",
                "Radial: turn copies with their position (false: keep them upright).",
            )
            .def("true"),
            Field::opt("count2", "int", "Grid: repeats of the row along offset2.")
                .range(1.0, 10000.0),
            Field::opt("offset2", "number[3]", "Grid: translation between rows."),
            Field::opt("count3", "int", "Grid: repeats of all rows along offset3.")
                .range(1.0, 10000.0),
            Field::opt("offset3", "number[3]", "Grid: translation between layers."),
        ],
        example: r#"{"type":"array","count":4,"offset":[1.2,0,0]}"#,
    },
    ModifierSpec {
        ty: "solidify",
        summary: "Thickness: an inner shell plus rim quads along boundaries.",
        fields: &[
            Field::req("thickness", "number", "Wall thickness.").positive(),
            Field::opt(
                "offset",
                "number",
                "Placement: -1 inwards, 1 outwards, 0 centred.",
            )
            .def("-1")
            .range(-1.0, 1.0),
            Field::opt("even_thickness", "bool", "Keep wall thickness at corners.").def("false"),
            Field::opt("fill_rim", "bool", "Close boundaries with rim quads.").def("true"),
        ],
        example: r#"{"type":"solidify","thickness":0.02}"#,
    },
    ModifierSpec {
        ty: "boolean",
        summary: "Live boolean with another object, read as it is now (its own modifiers applied); both closed. A missing or open operand: the stage passes its input through with an error.",
        fields: &[
            Field::req("with", "string", "The operand object (not this one; no cycles). Renaming it updates this."),
            Field::req("mode", "string", "union, difference (this minus with) or intersection.")
                .enums(&["union", "difference", "intersection"]),
        ],
        example: r#"{"type":"boolean","with":"cutter","mode":"difference"}"#,
    },
    ModifierSpec {
        ty: "weld",
        summary: "Blender's Weld: merges vertices closer than distance (greedily in id order, or along edges), each at its group's mean; collapsed faces are removed.",
        fields: &[
            Field::opt("distance", "number", "Merge distance (all: pairs strictly closer merge; connected: groups whose means are at most this far apart).")
                .def("0.001")
                .at_least(0.0),
            Field::opt("mode", "string", "all: any close vertices; connected: only along edges, chains while their mean stays close.")
                .def("\"all\"")
                .enums(&["all", "connected"]),
        ],
        example: r#"{"type":"weld","distance":0.001}"#,
    },
    ModifierSpec {
        ty: "smooth",
        summary: "Blender's Smooth: each pass moves every vertex (borders too) factor of the way to the mean of its edges' midpoints.",
        fields: &[
            Field::opt("factor", "number", "Share of the way per pass; outside 0..1 overshoots or pushes apart.")
                .def("0.5")
                .range(-10.0, 10.0),
            Field::opt("repeat", "int", "Passes.").def("1").range(0.0, 1000.0),
            Field::opt("axes", "string", "Axes that may change, letters from xyz.").def("\"xyz\""),
        ],
        example: r#"{"type":"smooth","factor":0.5,"repeat":10}"#,
    },
    ModifierSpec {
        ty: "cast",
        summary: "Blender's Cast: moves vertices factor of the way towards a sphere, cylinder or cuboid about center.",
        fields: &[
            Field::opt("shape", "string", "Target shape.")
                .def("\"sphere\"")
                .enums(&["sphere", "cylinder", "cuboid"]),
            Field::opt("factor", "number", "Share of the way (1 reaches the shape).")
                .def("0.5")
                .range(-10.0, 10.0),
            Field::opt("radius", "number", "Only vertices this close to center move (0: all).")
                .def("0")
                .at_least(0.0),
            Field::opt("size", "number", "Shape radius or half side (0: automatic, the mean distance; cuboid: the bounds).")
                .def("0")
                .at_least(0.0),
            Field::opt("size_from_radius", "bool", "Use radius as the size when radius > 0.").def("true"),
            Field::opt("axes", "string", "Axes along which vertices may move, letters from xyz.").def("\"xyz\""),
            Field::opt("center", "number[3]", "Centre of the shape.").def("[0,0,0]"),
            Field::opt("cylinder_axis", "string", "The cylinder's axis.")
                .def("\"y\"")
                .enums(&["x", "y", "z"]),
        ],
        example: r#"{"type":"cast","shape":"sphere","factor":1}"#,
    },
    ModifierSpec {
        ty: "shrinkwrap",
        summary: "Moves every vertex onto another object's surface (its evaluated mesh, read live like a boolean's operand); topology kept. offset is kept along the line from the surface point to the vertex, as snap says.",
        fields: &[
            Field::req("target", "string", "The object to wrap onto (not this one; no cycles). Renaming it updates this."),
            Field::opt("mode", "string", "nearest: closest surface point; project: a ray along axis (or the vertex normal); nearest_vertex: closest target vertex.")
                .def("\"nearest\"")
                .enums(&["nearest", "project", "nearest_vertex"]),
            Field::opt("snap", "string", "on_surface: offset towards the vertex; outside_surface: towards the outside; above_surface: along the target's smooth normal; inside / outside: only vertices outside / inside (or nearer than offset) move. Not for nearest_vertex.")
                .def("\"on_surface\"")
                .enums(&["on_surface", "inside", "outside", "outside_surface", "above_surface"]),
            Field::opt("offset", "number", "Distance kept from the target.").def("0"),
            Field::opt("axis", "string | number[3]", "project: ray direction, a name or a vector (default: each vertex's normal).")
                .enums(&["x", "y", "z"]),
            Field::opt("positive", "bool", "project: cast along the direction.").def("true"),
            Field::opt("negative", "bool", "project: cast against it (both: the nearer hit).").def("false"),
            Field::opt("cull", "string", "project: ignore hits on faces' front or back sides (a culled first hit blocks the ray).")
                .def("\"off\"")
                .enums(&["off", "front", "back"]),
            Field::opt("invert_cull", "bool", "project: swap the culled side for the negative ray.").def("false"),
            Field::opt("limit", "number", "project: longest ray (0: no limit). Vertices whose rays miss stay.")
                .def("0")
                .at_least(0.0),
        ],
        example: r#"{"type":"shrinkwrap","target":"body","offset":0.01}"#,
    },
    ModifierSpec {
        ty: "wireframe",
        summary: "Struts along every face edge: 4-sided tubes (2 quads per face corner, plus 2 per boundary edge with boundary).",
        fields: &[
            Field::opt("thickness", "number", "Strut thickness.").def("0.02").positive(),
            Field::opt("offset", "number", "Placement: 0 centred on the surface, 1 outside, -1 inside.")
                .def("0")
                .range(-1.0, 1.0),
            Field::opt("even_thickness", "bool", "Keep the strut width at sharp corners.").def("true"),
            Field::opt("relative_thickness", "bool", "Thickness times the mean edge length at each vertex.").def("false"),
            Field::opt("replace_original", "bool", "Drop the input faces (false: keep them too).").def("true"),
            Field::opt("boundary", "bool", "Close the struts along open borders.").def("false"),
        ],
        example: r#"{"type":"wireframe","thickness":0.02}"#,
    },
    ModifierSpec {
        ty: "remesh",
        summary: "Rebuilds the input as an even grid of quads, closed and manifold (Blender's Remesh, Voxel mode); see the remesh op for open and overlapping input.",
        fields: &[
            Field::req("voxel_size", "number", "Voxel edge length, about the quads' edge length.").positive(),
            Field::opt("adaptivity", "number", "Simplify flat areas into triangles, with up to this many voxels of error; a part only a few voxels across can shrink to a few triangles.")
                .def("0")
                .range(0.0, 1.0),
            Field::opt("project", "bool", "Move the vertices onto the input's surface.").def("false"),
        ],
        example: r#"{"type":"remesh","voxel_size":0.05}"#,
    },
    ModifierSpec {
        ty: "decimate",
        summary: "Simplifies by edge collapse (Blender's Decimate, Collapse mode), live. Give exactly one of ratio, triangles, error; the result is all triangles.",
        fields: &[
            Field::opt("ratio", "number", "Keep this fraction of the triangles.").above_up_to(0.0, 1.0),
            Field::opt("triangles", "int", "Keep at most this many triangles."),
            Field::opt("error", "number", "Collapse while the error stays below this, relative to the bounding-box diagonal.").at_least(0.0),
            Field::opt("feature_angle", "number", "Keep edges sharper than this many degrees. Default: none.").range(0.0, 180.0),
            Field::opt("lock_boundary", "bool", "Never move border vertices.").def("false"),
            Field::opt("keep_shells", "bool", "Never remove a small shell entirely.").def("false"),
            Field::opt("preserve_seams", "bool", "Keep UV seams in place.").def("true"),
            Field::opt("guard", "bool", "Also bound the largest error, as the decimate op does; several times slower.").def("false"),
        ],
        example: r#"{"type":"decimate","ratio":0.25}"#,
    },
    ModifierSpec {
        ty: "skin",
        summary: "Adds square tubes around a skeleton of points and edges to the input (Blender's Skin); follow it with subdivide for a smooth shape. The skin_mesh op makes the same as a new object, optionally rigged.",
        fields: &[
            Field::req("points", "number[3][]", "Skeleton points [[x,y,z],...]."),
            Field::opt("edges", "int[2][]", "Edges, each [a, b] point indices (default: a chain in order)."),
            Field::opt("radius", "number", "Half the tube's width.").def("0.25").positive(),
            Field::opt("radii", "number[]", "One radius per point, instead of radius."),
            Field::opt("even", "bool", "Cut the tubes into about square faces; false: one long face per side and edge.").def("true"),
        ],
        example: r#"{"type":"skin","points":[[0,0,0],[0,1,0]],"radius":0.1}"#,
    },
    ModifierSpec {
        ty: "simple_deform",
        summary: "Twist, bend, taper or stretch along an axis (Blender's Simple Deform), in the frame of origin and origin_rotate_deg (Blender's origin object).",
        fields: &[
            Field::req("mode", "string", "twist and bend take angle_deg; taper and stretch take factor.")
                .enums(&["twist", "bend", "taper", "stretch"]),
            Field::opt("angle_deg", "number", "Twist, bend: the angle over the limited range.")
                .def("45")
                .range(-36000.0, 36000.0),
            Field::opt("factor", "number", "Taper, stretch: the amount.")
                .def("0.785398")
                .range(-1e6, 1e6),
            Field::opt("axis", "string", "Deform axis in the origin's frame.")
                .def("\"x\"")
                .enums(&["x", "y", "z"]),
            Field::opt("limits", "number[2]", "[lower, upper] in 0..=1: the part of the mesh's extent that deforms; the rest follows rigidly.")
                .def("[0,1]"),
            Field::opt("origin", "number[3]", "The deform's origin; the amount grows with the distance from it.")
                .def("[0,0,0]"),
            Field::opt("origin_rotate_deg", "number[3]", "The origin frame's rotation, Euler degrees X then Y then Z.")
                .def("[0,0,0]"),
            Field::opt("lock", "string[]", "Taper, stretch: axes whose coordinate stays.")
                .def("[]")
                .enums(&["x", "y", "z"]),
        ],
        example: r#"{"type":"simple_deform","mode":"twist","axis":"z","angle_deg":90}"#,
    },
    ModifierSpec {
        ty: "lattice",
        summary: "Free-form deform by a lattice of control points over bounds_min..bounds_max (default: the input's box); move points with points.",
        fields: &[
            Field::opt("resolution", "int[3]", "Points per axis [u, v, w], each 2..=64.")
                .def("[2,2,2]"),
            Field::opt("interpolation", "string", "How points blend (bspline is smooth and does not reach moved points).")
                .def("\"bspline\"")
                .enums(&["bspline", "linear", "catmull_rom", "cardinal"]),
            Field::opt("bounds_min", "number[3]", "Lattice corner with the least coordinates. Default: the input's bounding box."),
            Field::opt("bounds_max", "number[3]", "Lattice corner with the greatest coordinates. Default: the input's bounding box."),
            Field::opt("points", "lattice_point[]", "The moved points, each {index:[i,j,k], offset:[x,y,z]} or {index, position:[x,y,z]}; the rest stay at rest.")
                .def("[]"),
            Field::opt("strength", "number", "Scales the displacement.").def("1"),
        ],
        example: r#"{"type":"lattice","resolution":[3,3,3],"points":[{"index":[1,1,2],"offset":[0,0,0.3]}]}"#,
    },
    ModifierSpec {
        ty: "curve_deform",
        summary: "Lays the mesh along a curve object (Blender's Curve modifier): the coordinate along axis becomes distance on the curve's first spline, the others become offsets to its left and up. Follows curve_edit live. Give the mesh enough edge loops along axis to bend.",
        fields: &[
            Field::req("curve", "string", "Curve object (curve_create)."),
            Field::opt("axis", "string", "Mesh axis that follows the curve; a minus sign runs it backwards.").def("\"x\"").enums(&["x", "y", "z", "-x", "-y", "-z"]),
            Field::opt("stretch", "bool", "Multiply the coordinate by the curve's length; with bounds the mesh fills the whole curve.").def("false"),
            Field::opt("bounds", "bool", "Measure from the mesh's own start instead of the scene's origin.").def("false"),
            Field::opt("radius", "bool", "Scale the offsets by the curve's point radii.").def("true"),
        ],
        example: r#"{"type":"curve_deform","curve":"path","stretch":true,"bounds":true}"#,
    },
    ModifierSpec {
        ty: "wave",
        summary: "A travelling wave along +Z (or the normals) from start, at frame time (Blender's Wave).",
        fields: &[
            Field::opt("height", "number", "Crest height.").def("0.5"),
            Field::opt("width", "number", "Distance between crests.").def("1.5").positive(),
            Field::opt("narrowness", "number", "Higher: narrower crests.").def("1.5").at_least(0.0),
            Field::opt("speed", "number", "Distance per frame (negative: towards start).").def("0.25"),
            Field::opt("time", "number", "The frame to show.").def("0"),
            Field::opt("time_offset", "number", "The frame the wave starts at.").def("0"),
            Field::opt("lifetime", "number", "Frames it lives (0: forever).").def("0").at_least(0.0),
            Field::opt("damping_time", "number", "Frames it takes to fade after its lifetime.").def("10").at_least(0.0),
            Field::opt("falloff_radius", "number", "Nothing moves beyond this distance from start (0: no falloff).").def("0").at_least(0.0),
            Field::opt("start", "number[2]", "Start [x, y].").def("[0,0]"),
            Field::opt("motion_x", "bool", "Travel along X (with motion_y: in circles).").def("true"),
            Field::opt("motion_y", "bool", "Travel along Y.").def("true"),
            Field::opt("cyclic", "bool", "Repeat the wave behind its front.").def("true"),
            Field::opt("along_normals", "bool", "Displace along the vertex normals instead of +Z.").def("false"),
            Field::opt("normal_axes", "string[]", "With along_normals: the normal components used.")
                .def("[\"x\",\"y\",\"z\"]")
                .enums(&["x", "y", "z"]),
        ],
        example: r#"{"type":"wave","height":0.1,"width":0.5,"narrowness":4,"time":10}"#,
    },
];

/// The settings of a rig constraint (the `constraint` type); which ones a
/// type takes is in [`constraint_schema`].
pub const CONSTRAINT_FIELDS: &[Field] = &[
    Field::opt("type", "string", "What it does (constraint_add needs it).").enums(&["copy_location", "copy_rotation", "copy_scale", "copy_transforms", "limit_location", "limit_rotation", "limit_scale", "damped_track", "track_to", "stretch_to", "child_of", "ik"]),
    Field::opt("target", "string | number[3]", "A joint of the same skeleton, or a world point."),
    Field::opt("target_object", "string", "Instead of target: another object (the centre of its box, an empty's origin; with its rotation, scale and keyed transform)."),
    Field::opt("target_euler", "number[3]", "Rotation of a point target, degrees (X, then Y, then Z)."),
    Field::opt("influence", "number", "0 (no effect) to 1.").def("1").range(0.0, 1.0),
    Field::opt("mute", "bool", "Switched off.").def("false"),
    Field::opt("space", "string", "Space the joint is written or limited in: world, pose (the skeleton's, before the object's transform), local (relative to bind under the posed parent). Default: world; limit_rotation and limit_scale local.").enums(&["world", "pose", "local"]),
    Field::opt("target_space", "string", "Space the target is read in. Default: space.").enums(&["world", "pose", "local"]),
    Field::opt("axes", "string[]", "Axes copied. Default: all.").enums(&["x", "y", "z"]),
    Field::opt("invert", "string[]", "Axes negated. Default: none.").enums(&["x", "y", "z"]),
    Field::opt("offset", "bool", "copy_location: add to the joint's own position; copy_scale: multiply its own scale.").def("false"),
    Field::opt("mix", "string", "copy_rotation, copy_transforms: replace; before (target * own, like a parent); after (own * target, like a child); add (Euler angles, rotation only).").def("\"replace\"").enums(&["replace", "add", "before", "after"]),
    Field::opt("power", "number", "copy_scale: exponent of the target's scale.").def("1").range(-100.0, 100.0),
    Field::opt("uniform", "bool", "copy_scale: one factor of the same volume.").def("false"),
    Field::opt("x", "number[2]", "limit_*: [min, max] on X (rotation: degrees)."),
    Field::opt("y", "number[2]", "limit_*: [min, max] on Y."),
    Field::opt("z", "number[2]", "limit_*: [min, max] on Z."),
    Field::opt("track_axis", "string", "damped_track, track_to, stretch_to: the joint's axis that points at the target.").def("\"y\"").enums(&["x", "y", "z", "-x", "-y", "-z"]),
    Field::opt("up_axis", "string", "track_to: the joint's axis kept upright.").def("\"z\"").enums(&["x", "y", "z"]),
    Field::opt("up", "number[3]", "track_to: world direction of up.").def("[0, 1, 0]"),
    Field::opt("rest_length", "number", "stretch_to: distance at which nothing stretches. Default: joint to target in bind pose."),
    Field::opt("bulge", "number", "stretch_to: 1 keeps the volume (thins as it stretches), 0 keeps the width.").def("1").range(0.0, 100.0),
    Field::opt("inverse", "string", "child_of: keep holds the joint where it is now; none applies the target's whole transform.").def("\"keep\"").enums(&["keep", "none"]),
    Field::opt("use_location", "bool", "child_of: follow the position.").def("true"),
    Field::opt("use_rotation", "bool", "child_of: follow the rotation.").def("true"),
    Field::opt("use_scale", "bool", "child_of: follow the scale.").def("true"),
    Field::opt("chain_length", "int", "ik: joints above this one that turn; 0: all, up to the root.").def("2").at_least(0.0),
    Field::opt("pole", "string | number[3]", "ik: a joint or world point the chain bends towards (its first joint must have no limits)."),
    Field::opt("pole_object", "string", "ik: instead of pole, an object."),
    Field::opt("pole_angle", "number", "ik: extra turn about the line from the first joint to the target, degrees.").def("0"),
    Field::opt("iterations", "int", "ik: most solver steps (two free joints take none).").def("100").range(1.0, 1000.0),
    Field::opt("tolerance", "number", "ik: distance accepted. Default: 1e-5 of the chain's length."),
    Field::opt("limits", "joint limits", "ik: angle ranges of chain joints relative to bind, degrees."),
    Field::opt("max_stretch", "number", "ik: how far the chain may lengthen (joints move apart) when the target is out of reach; not with limits.").def("1").range(1.0, 1e6),
];

/// The rig constraint schema (`"constraint"` / `"constraint keys"`).
pub fn constraint_schema() -> Value {
    let types: Map<String, Value> = CONSTRAINT_FIELDS[0]
        .enum_values
        .iter()
        .filter_map(|t| {
            let k = super::constraint_cmd::keys_of_name(t)?;
            Some(((*t).to_string(), json!(k)))
        })
        .collect();
    json!({
        "doc": "A constraint's settings. Every type takes influence and mute, plus the keys listed under types; another key is an error.",
        "types": types,
        "fields": CONSTRAINT_FIELDS.iter().map(field_json).collect::<Vec<_>>(),
    })
}

/// The modifier object schema (`"modifier"` / `"modifier[]"` field types).
pub fn modifier_schema() -> Value {
    let types: Vec<Value> = MODIFIER_TYPES
        .iter()
        .map(|m| {
            json!({
                "type": m.ty,
                "summary": m.summary,
                "fields": m.fields.iter().map(field_json).collect::<Vec<_>>(),
                "example": serde_json::from_str::<Value>(m.example).unwrap_or(Value::Null),
            })
        })
        .collect();
    json!({
        "doc": "A modifier is a JSON object with \"type\" and that type's fields, plus optional \"enabled\" (default true; a disabled modifier passes its input through). The stack is evaluated in order on top of the object's mesh (the cage); preview and export_glb show the result.",
        "common": [field_json(&Field::opt("enabled", "bool", "Run this modifier.").def("true"))],
        "types": types,
    })
}

/// Declares every [`CommandError`] variant once: a sample value (to read its
/// wire code and fields) and its meaning. The generated exhaustive `match`
/// makes a new variant without a line here a compile error.
macro_rules! errors {
    ($($v:ident $({ $($f:ident : $val:expr),* $(,)? })? => $meaning:expr;)*) => {
        fn error_samples() -> Vec<(CommandError, &'static str)> {
            vec![$((CommandError::$v $({ $($f: $val),* })?, $meaning)),*]
        }
        #[allow(dead_code)]
        fn exhaustive(e: &CommandError) {
            match e {
                $(CommandError::$v { .. } => {})*
            }
        }
    };
}

errors! {
    Parse { detail: String::new(), field: Some(String::new()), expected: Some(String::new()) } =>
        "not JSON, unknown op, unknown or missing field, or a wrong type; detail names it, field gives the key's full path (noise.seed) and expected its type, when they can be told (with the field's bound when a number breaks it: \"int, count >= 1\")";
    UnknownObject { name: String::new(), available: Vec::new() } =>
        "no object has that name; available lists the names";
    ObjectExists { name: String::new() } =>
        "the name is taken; pick another (the reply's free_name is one that is free) or delete_object it first";
    FaceNotFound { object: String::new(), face: 0, faces: 0, face_slots: 0 } =>
        "a face id is out of range or deleted; faces / face_slots give the valid range";
    VertexNotFound { object: String::new(), vertex: 0, vertices: 0, vertex_slots: 0 } =>
        "a vertex id is out of range or deleted; vertices / vertex_slots give the valid range";
    EdgeNotFound { object: String::new(), edge: [0, 0] } =>
        "the two vertex ids are not joined by an edge";
    EmptySelection { object: String::new(), needed: Domain::Faces, current: Domain::Faces } =>
        "the command needs a selection in domain needed (or explicit ids) and there is none";
    InvalidArgument { field: String::new(), reason: String::new(), valid_range: Some(String::new()), hint: Some(String::new()) } =>
        "a value is out of range or inconsistent; field and reason say which, valid_range (from the field's own bound when it has one: \"count >= 1\") and hint (when present) what is accepted";
    BudgetExceeded { op: String::new(), estimated_faces: 0, limit: 0, limit_kind: Some(String::new()), field: Some(String::new()), hint: String::new() } =>
        "the op would make more faces than the session's max_faces for one object (limit_kind \"object\"), or (limit_kind \"total\") bring all objects together over max_total_faces; checked before allocating, nothing changed; field names the driving argument, set_limits raises the limits. limit_kind \"weights\": auto_weights / transfer_weights over the fixed work cap (vertices x deforming joints); decimate or use fewer joints. limit_kind \"shape_keys\": shape_key_add / shape_key_mirror / join over the fixed offset cap (vertex slots x keys); remove keys or decimate";
    NotImplemented { op: String::new() } =>
        "the op is part of the API but not in this build yet";
    UnsupportedOp { op: String::new(), feature: String::new(), hint: String::new() } =>
        "this meshforge build was compiled without the cargo feature the op needs (see unavailable_ops); nothing changed";
    OpFailed { op: String::new(), reason: String::new() } =>
        "the kernel refused the edit; reason says why";
    CheckFailed { op: String::new(), reason: String::new(), failures: Vec::new(), failures_total: Some(0), hint: String::new() } =>
        "a check command's require was not met (check_contacts: floating or intersecting objects); nothing changed; failures lists each object with detail (what to do) and fix (a ready command or batch), at most 100, any with a fix first; failures_total, when present, is how many there are";
    Import { format: String::new(), reason: String::new() } =>
        "decoding an imported file failed";
    Export { reason: String::new() } =>
        "encoding the export failed (e.g. no objects)";
    UnknownCheckpoint { name: String::new(), available: Vec::new() } =>
        "no checkpoint has that name; available lists the names (list_checkpoints)";
    CheckpointLimit { name: String::new(), limit_kind: String::new(), would_hold: 0, limit: 0, checkpoints: Vec::new() } =>
        "the checkpoint would go over the checkpoint memory cap (limit_kind \"memory\", bytes) or count (\"count\"); nothing changed; checkpoints (largest first) shows what drop_checkpoint would free";
    NothingToUndo => "undo with an empty undo history (see history.undo in any result)";
    NothingToRedo => "redo with an empty redo history (see history.redo in any result)";
    Internal { reason: String::new() } =>
        "a kernel bug; the command was rolled back";
}

fn num(x: f64) -> Value {
    if x.fract() == 0.0 && x.abs() < 1e15 {
        json!(x as i64)
    } else {
        json!(x)
    }
}

fn field_json(f: &Field) -> Value {
    let mut m = Map::new();
    m.insert("name".into(), json!(f.name));
    m.insert("type".into(), json!(f.ty));
    m.insert("required".into(), json!(f.required));
    if let Some(d) = f.default {
        m.insert(
            "default".into(),
            serde_json::from_str(d).unwrap_or(Value::Null),
        );
    }
    if let Some(r) = f.range {
        let mut rm = Map::new();
        if let Some(x) = r.min {
            rm.insert("min".into(), num(x));
        }
        if let Some(x) = r.max {
            rm.insert("max".into(), num(x));
        }
        if r.min_exclusive {
            rm.insert("min_exclusive".into(), json!(true));
        }
        m.insert("range".into(), Value::Object(rm));
    }
    if !f.enum_values.is_empty() {
        m.insert("enum".into(), json!(f.enum_values));
    }
    m.insert("doc".into(), json!(f.doc));
    if !f.children.is_empty() {
        m.insert(
            "fields".into(),
            json!(f.children.iter().map(field_json).collect::<Vec<_>>()),
        );
    }
    Value::Object(m)
}

/// The spec of one op.
pub fn op_spec(op: &str) -> Option<&'static OpSpec> {
    let op = OP_ALIASES
        .iter()
        .find(|(alias, _)| *alias == op)
        .map_or(op, |(_, target)| *target);
    OPS.iter().find(|s| s.op == op)
}

/// Other names the parser accepts for an op (its serde aliases):
/// `(alias, op)`. The JSON Schema and GBNF exports accept them too, and
/// [`op_spec`] resolves them.
pub const OP_ALIASES: &[(&str, &str)] = &[("tube", "pipe"), ("lathe", "revolve")];

/// The aliases of `op` (see [`OP_ALIASES`]).
pub fn op_aliases(op: &str) -> Vec<&'static str> {
    OP_ALIASES
        .iter()
        .filter(|(_, target)| *target == op)
        .map(|(alias, _)| *alias)
        .collect()
}

/// One op as JSON: `{"op","summary","fields":[...],"example"}`.
pub fn op_json(spec: &OpSpec) -> Value {
    json!({
        "op": spec.op,
        "summary": spec.summary,
        "fields": spec.fields.iter().map(field_json).collect::<Vec<_>>(),
        "example": serde_json::from_str::<Value>(spec.example).unwrap_or(Value::Null),
    })
}

/// Finds the key a parse error is about, for [`CommandError::Parse`]'s
/// `field` (a dotted path for nested keys, e.g. `noise.seed`) and
/// `expected` (its type in the [`TYPES`] vocabulary), by checking the
/// command against its op's [`OpSpec`]. `(None, None)` when it cannot tell.
pub(crate) fn locate_parse_error(v: &Value, detail: &str) -> (Option<String>, Option<String>) {
    let Some(obj) = v.as_object() else {
        return (None, None);
    };
    let Some(spec) = obj.get("op").and_then(Value::as_str).and_then(op_spec) else {
        // An unknown op name: the parser's message lists the ops.
        let ty = (!obj.get("op").is_some_and(Value::is_string)).then(|| "string".into());
        return (Some("op".into()), ty);
    };
    let named = |prefix: &str| -> Option<String> {
        let rest = &detail[detail.find(prefix)? + prefix.len()..];
        let rest = rest.strip_prefix('`')?;
        Some(rest[..rest.find('`')?].to_string())
    };
    // Selector keys are listed in SELECTOR_KEYS / EDGE_SELECTOR_KEYS, not
    // as fields.
    if let Some(k) = named("unknown field ") {
        for f in spec
            .fields
            .iter()
            .filter(|f| matches!(f.ty, "selector" | "edge_selector"))
        {
            let Some(Value::Object(sel)) = obj.get(f.name) else {
                continue;
            };
            if sel.contains_key(&k) {
                return (Some(format!("{}.{k}", f.name)), Some(f.ty.into()));
            }
            // A bad key inside a nested face selector (of, a, b).
            if f.ty == "edge_selector" {
                for n in ["of", "a", "b"] {
                    if sel
                        .get(n)
                        .and_then(Value::as_object)
                        .is_some_and(|o| o.contains_key(&k))
                    {
                        return (Some(format!("{}.{n}.{k}", f.name)), Some("selector".into()));
                    }
                }
            }
        }
    }
    let found = if let Some(k) = named("unknown variant ") {
        // An unknown modifier type (the only tagged values inside commands;
        // an unknown op was handled above).
        let types: Vec<&str> = MODIFIER_TYPES.iter().map(|m| m.ty).collect();
        let expected = Some(format!("one of {}", types.join(", ")));
        spec.fields
            .iter()
            .find_map(|f| match (f.ty, obj.get(f.name)) {
                ("modifier", Some(v))
                    if v.get("type").and_then(Value::as_str) == Some(k.as_str()) =>
                {
                    Some((format!("{}.type", f.name), expected.clone()))
                }
                ("modifier[]", Some(Value::Array(a))) => a
                    .iter()
                    .position(|v| v.get("type").and_then(Value::as_str) == Some(k.as_str()))
                    .map(|i| (format!("{}.{i}.type", f.name), expected.clone())),
                _ => None,
            })
            // An unknown value of an enum field (`"include":["closed"]`,
            // `"edges":"y"`): name the key and list the values once.
            .or_else(|| {
                let names = super::hints::expected_names(detail);
                let one_of = (!names.is_empty()).then(|| format!("one of {}", names.join(", ")));
                enum_path(spec.fields, obj, &k, "")
                    .or_else(|| value_path(obj, &k, ""))
                    .map(|p| (p, one_of))
            })
    } else if let Some(k) = named("unknown field ") {
        find_key(spec.fields, obj, "", &|fields, o, key| {
            key == k && fields.iter().all(|f| f.name != key) && o.contains_key(key)
        })
        .map(|p| (p, None))
    } else if let Some(k) = named("missing field ") {
        find_missing(spec.fields, obj, "", &k)
    } else {
        None
    };
    match found.or_else(|| find_mismatch(spec.fields, obj, "")) {
        Some((p, ty)) => (Some(p), ty),
        // A selector's own check failed (e.g. no key, or two): name it.
        None => match spec
            .fields
            .iter()
            .find(|f| matches!(f.ty, "selector" | "edge_selector") && obj.contains_key(f.name))
        {
            Some(f) => (Some(f.name.to_string()), Some(f.ty.to_string())),
            None => (None, None),
        },
    }
}

/// The dotted path of a field with allowed values (`enum_values`) whose
/// value in `obj` is, or (an array) holds, `s`, searching nested fields
/// too. Preferred over [`value_path`], which takes any key.
fn enum_path(
    fields: &'static [Field],
    obj: &Map<String, Value>,
    s: &str,
    prefix: &str,
) -> Option<String> {
    let has = |v: &Value| match v {
        Value::String(x) => x == s,
        Value::Array(a) => a.iter().any(|x| x.as_str() == Some(s)),
        _ => false,
    };
    for f in fields {
        if !f.enum_values.is_empty() && obj.get(f.name).is_some_and(has) {
            return Some(join_path(prefix, f.name));
        }
    }
    for (fs, o, p) in nested(fields, obj, prefix) {
        if let Some(found) = enum_path(fs, o, s, &p) {
            return Some(found);
        }
    }
    None
}

/// The dotted key path of the first string value `s` in `obj` (an array
/// of strings counts as its key's value).
fn value_path(obj: &Map<String, Value>, s: &str, prefix: &str) -> Option<String> {
    for (k, v) in obj {
        let path = format!("{prefix}{k}");
        match v {
            Value::String(x) if x == s => return Some(path),
            Value::Array(a) if a.iter().any(|x| x.as_str() == Some(s)) => return Some(path),
            Value::Object(o) => {
                if let Some(p) = value_path(o, s, &format!("{path}.")) {
                    return Some(p);
                }
            }
            _ => {}
        }
    }
    None
}

/// Keys of a nested object value: a field's `children`, or the parameters
/// of a modifier object's type.
fn nested_fields(f: &Field, v: &Value) -> Option<&'static [Field]> {
    if !f.children.is_empty() {
        return Some(f.children);
    }
    if f.ty == "modifier" {
        let ty = v.get("type")?.as_str()?;
        return MODIFIER_TYPES.iter().find(|m| m.ty == ty).map(|m| m.fields);
    }
    if matches!(f.ty, "constraint" | "constraint keys") {
        return Some(CONSTRAINT_FIELDS);
    }
    None
}

/// The nested objects of `obj` with their fields and paths (modifier
/// arrays as `modifiers.0`, ...).
fn nested<'a>(
    fields: &'static [Field],
    obj: &'a Map<String, Value>,
    prefix: &str,
) -> Vec<(&'static [Field], &'a Map<String, Value>, String)> {
    let mut out = Vec::new();
    for f in fields {
        match obj.get(f.name) {
            Some(v @ Value::Object(o)) => {
                if let Some(c) = nested_fields(f, v) {
                    out.push((c, o, join_path(prefix, f.name)));
                }
            }
            // Loft sections and skeleton joints: `sections[2].offset`, the
            // form loft's own errors use.
            Some(Value::Array(a))
                if matches!(
                    f.ty,
                    "section[]" | "joint[]" | "surface_point[]" | "light[]" | "collider_motion[]" | "motion_key[]" | "cloth_region[]" | "cloth_target_region[]" | "lattice_point[]" | "spline[]" | "curve_point[]"
                ) =>
            {
                let el = match f.ty {
                    "section[]" => LOFT_SECTION_FIELDS,
                    "joint[]" => JOINT_FIELDS,
                    "light[]" => LIGHT_FIELDS,
                    "collider_motion[]" => COLLIDER_MOTION_FIELDS,
                    "motion_key[]" => MOTION_KEY_FIELDS,
                    "cloth_region[]" => CLOTH_REGION_FIELDS,
                    "cloth_target_region[]" => CLOTH_TARGET_REGION_FIELDS,
                    "lattice_point[]" => LATTICE_POINT_FIELDS,
                    "spline[]" => SPLINE_FIELDS,
                    "curve_point[]" => CURVE_POINT_FIELDS,
                    _ => SURFACE_POINT_FIELDS,
                };
                for (i, v) in a.iter().enumerate() {
                    if let Value::Object(o) = v {
                        out.push((el, o, format!("{}[{i}]", join_path(prefix, f.name))));
                    }
                }
            }
            Some(Value::Array(a)) if f.ty == "modifier[]" => {
                let el = Field {
                    ty: "modifier",
                    ..*f
                };
                for (i, v) in a.iter().enumerate() {
                    if let (Some(c), Value::Object(o)) = (nested_fields(&el, v), v) {
                        out.push((c, o, format!("{}.{i}", join_path(prefix, f.name))));
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn join_path(prefix: &str, key: &str) -> String {
    if prefix.is_empty() {
        key.to_string()
    } else {
        format!("{prefix}.{key}")
    }
}

/// Test for [`find_key`]: does `key` of this object (with these fields) match?
type KeyTest<'a> = &'a dyn Fn(&[Field], &Map<String, Value>, &str) -> bool;

/// First key (depth first) of `obj` or a nested object for which `hit`
/// holds; `op` at the top level is skipped.
fn find_key(
    fields: &'static [Field],
    obj: &Map<String, Value>,
    prefix: &str,
    hit: KeyTest<'_>,
) -> Option<String> {
    for key in obj.keys() {
        if prefix.is_empty() && key == "op" {
            continue;
        }
        if hit(fields, obj, key) {
            return Some(join_path(prefix, key));
        }
    }
    for (c, o, path) in nested(fields, obj, prefix) {
        if let Some(p) = find_key(c, o, &path, hit) {
            return Some(p);
        }
    }
    None
}

fn find_missing(
    fields: &'static [Field],
    obj: &Map<String, Value>,
    prefix: &str,
    key: &str,
) -> Option<(String, Option<String>)> {
    if let Some(f) = fields
        .iter()
        .find(|f| f.name == key && f.required && !obj.contains_key(key))
    {
        return Some((join_path(prefix, key), Some(f.ty.to_string())));
    }
    for (c, o, path) in nested(fields, obj, prefix) {
        if let Some(r) = find_missing(c, o, &path, key) {
            return Some(r);
        }
    }
    None
}

/// First present key whose value does not have its declared type.
fn find_mismatch(
    fields: &'static [Field],
    obj: &Map<String, Value>,
    prefix: &str,
) -> Option<(String, Option<String>)> {
    for f in fields {
        let Some(v) = obj.get(f.name) else { continue };
        if v.is_null() && !f.required {
            continue;
        }
        let path = join_path(prefix, f.name);
        if !value_has_type(f.ty, v) {
            let expected = numeric_expectation(f, v).unwrap_or_else(|| f.ty.to_string());
            return Some((path, Some(expected)));
        }
    }
    for (c, o, path) in nested(fields, obj, prefix) {
        if let Some(r) = find_mismatch(c, o, &path) {
            return Some(r);
        }
    }
    None
}

/// Whether `v` fits a [`TYPES`] type (unknown types match anything).
fn value_has_type(ty: &str, v: &Value) -> bool {
    let num = |x: &Value| x.is_number();
    let int = |x: &Value| x.as_u64().is_some();
    let arr = |x: &Value, n: Option<usize>, el: &dyn Fn(&Value) -> bool| {
        x.as_array()
            .is_some_and(|a| n.is_none_or(|n| a.len() == n) && a.iter().all(el))
    };
    match ty {
        "string" | "base64" => v.is_string(),
        "number" => num(v),
        "int" => int(v),
        "bool" => v.is_boolean(),
        "number[2]" => arr(v, Some(2), &num),
        "number[3]" => arr(v, Some(3), &num),
        "number[]" => arr(v, None, &num),
        "number[4]" => arr(v, Some(4), &num),
        "number[3|4]" => arr(v, None, &num),
        "number[3|4][]" => arr(v, None, &|x: &Value| arr(x, None, &num)),
        "int[]" => arr(v, None, &int),
        "int[2]" => arr(v, Some(2), &int),
        "int[3]" => arr(v, Some(3), &int),
        "string[]" => arr(v, None, &|x: &Value| x.is_string()),
        "string | string[]" => v.is_string() || arr(v, None, &|x: &Value| x.is_string()),
        "int[2][]" => arr(v, None, &|x: &Value| arr(x, Some(2), &int)),
        "int[][2]" => arr(v, Some(2), &|x: &Value| arr(x, None, &int)),
        "number[2][]" => arr(v, None, &|x: &Value| arr(x, Some(2), &num)),
        "number[3][]" => arr(v, None, &|x: &Value| arr(x, Some(3), &num)),
        "number | number[2]" => num(v) || arr(v, Some(2), &num),
        "section[]" | "joint[]" | "surface_point[]" | "light[]" | "collider_motion[]" | "motion_key[]" | "cloth_region[]" | "cloth_target_region[]" | "lattice_point[]" | "spline[]" | "curve_point[]" => {
            arr(v, None, &|x: &Value| x.is_object())
        }
        "joint rotations" => v
            .as_object()
            .is_some_and(|m| m.values().all(|x| arr(x, Some(3), &num))),
        "joint transforms" => v.as_object().is_some_and(|m| m.values().all(|x| x.is_object())),
        "joint limits" => v.as_object().is_some_and(|m| m.values().all(|x| x.is_object())),
        "name weights" => v.as_object().is_some_and(|m| m.values().all(num)),
        "number | number[3]" => num(v) || arr(v, Some(3), &num),
        "string | number[3]" => v.is_string() || arr(v, Some(3), &num),
        "object" | "modifier" | "selector" | "edge_selector" | "modifier keys" | "recipe"
        | "constraint" | "constraint keys" => v.is_object(),
        "modifier[]" => arr(v, None, &|x: &Value| x.is_object()),
        _ => true,
    }
}

fn selector_keys_json(list: &[SelectorKey]) -> Vec<Value> {
    list.iter()
        .map(|k| {
            let mut m = Map::new();
            m.insert("key".into(), json!(k.key));
            m.insert("type".into(), json!(k.ty));
            m.insert("doc".into(), json!(k.doc));
            m.insert(
                "options".into(),
                json!(k.options.iter().map(field_json).collect::<Vec<_>>()),
            );
            m.insert(
                "example".into(),
                serde_json::from_str(k.example).unwrap_or(Value::Null),
            );
            Value::Object(m)
        })
        .collect()
}

/// The edge selector schema (`bevel`'s `select`).
pub fn edge_selector_schema() -> Value {
    json!({
        "doc": "Names edges without vertex ids: an object with exactly one of these keys, plus that key's options. Used by bevel's and loop_cut's \"select\" and uv_unwrap's \"seams_select\".",
        "exactly_one_of": selector_keys_json(EDGE_SELECTOR_KEYS),
        "edges_rules": EDGE_RULES,
        "examples": [
            {"edges":"border","of":{"tag":"top"}},
            {"edges":"between","a":{"tag":"top"},"b":{"tag":"side"}},
            {"edges":"vertical","within_deg":10},
            {"edges":"boundary"},
            {"sharper_than_deg":30}
        ],
    })
}

/// The `select` selector schema.
pub fn selector_schema() -> Value {
    let keys = selector_keys_json(SELECTOR_KEYS);
    json!({
        "doc": "The value of select's \"select\" field: an object with exactly one of these keys, plus that key's options. Combine with the current selection through select's \"mode\".",
        "exactly_one_of": keys,
        "modes": [
            {"mode": "replace", "doc": "the new set replaces the selection (default)"},
            {"mode": "add", "doc": "union with the current selection (same domain)"},
            {"mode": "subtract", "doc": "current selection minus the new set (same domain)"},
            {"mode": "intersect", "doc": "only elements in both (same domain)"},
        ],
    })
}

/// Every error code of the API: `[{"code","meaning","fields"}]`. `fields`
/// are the keys of the error object besides `code` and `message`.
pub fn error_codes() -> Value {
    let list: Vec<Value> = error_samples()
        .into_iter()
        .map(|(e, meaning)| {
            let v = serde_json::to_value(&e).unwrap_or(Value::Null);
            let code = v["code"].clone();
            let fields: Vec<String> = v
                .as_object()
                .map(|m| m.keys().filter(|k| *k != "code").cloned().collect())
                .unwrap_or_default();
            json!({"code": code, "meaning": meaning, "fields": fields})
        })
        .collect();
    Value::Array(list)
}

/// The whole schema: `{"ops":[...],"selector":{...},"error_codes":[...],"types":{...}}`.
/// `ops` lists the ops this build can run; ops compiled out (their cargo
/// feature is off) are listed as `unavailable_ops: [{"op","feature"}]`
/// instead (the key is absent when every op is available).
pub fn ops_schema() -> Value {
    let types: Map<String, Value> = TYPES
        .iter()
        .map(|(k, v)| ((*k).to_string(), json!(v)))
        .collect();
    let mut v = json!({
        "ops": OPS
            .iter()
            .filter(|s| unavailable_feature(s.op).is_none())
            .map(op_json)
            .collect::<Vec<_>>(),
        "selector": selector_schema(),
        "edge_selector": edge_selector_schema(),
        "modifier": modifier_schema(),
        "constraint": constraint_schema(),
        "common_fields": COMMON_FIELDS.iter().map(field_json).collect::<Vec<_>>(),
        "error_codes": error_codes(),
        "types": types,
    });
    let off: Vec<Value> = OPS
        .iter()
        .filter_map(|s| unavailable_feature(s.op).map(|f| json!({"op": s.op, "feature": f})))
        .collect();
    if !off.is_empty() {
        v["unavailable_ops"] = Value::Array(off);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// Backticked names after "expected" in a serde message.
    fn expected_names(msg: &str) -> BTreeSet<String> {
        let Some(i) = msg.find("expected") else {
            return BTreeSet::new();
        };
        msg[i..]
            .split('`')
            .skip(1)
            .step_by(2)
            .map(str::to_string)
            .collect()
    }

    fn parse(v: &Value) -> Result<Command, String> {
        serde_json::from_value::<Command>(v.clone()).map_err(|e| e.to_string())
    }

    /// Fields the parser accepts for `op` (an unknown-field probe).
    fn parser_fields(op: &str) -> BTreeSet<String> {
        let probe = json!({"op": op, "__schema_probe__": 0});
        match parse(&probe) {
            Ok(_) => panic!("{op}: the parser accepted an unknown field"),
            Err(m) if m.contains("there are no fields") => BTreeSet::new(),
            Err(m) => {
                assert!(m.contains("unknown field"), "{op}: {m}");
                expected_names(&m)
            }
        }
    }

    fn sample(ty: &str) -> Value {
        match ty {
            "string" => json!("x"),
            "number" => json!(1.5),
            "int" => json!(1),
            "bool" => json!(true),
            "number[2]" => json!([0.0, 0.0]),
            "number[3]" => json!([0.0, 1.0, 0.0]),
            "number[]" => json!([0.5, 0.5]),
            "int[]" => json!([0]),
            "int[2]" => json!([0, 1]),
            "int[3]" => json!([0, 1, 0]),
            "string[]" => json!(["x"]),
            "string | string[]" => json!("*"),
            "int[2][]" => json!([[0, 1]]),
            "int[][2]" => json!([[0, 1], [2, 3]]),
            "number[2][]" => json!([[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]),
            "number[3][]" => json!([[0.0, 0.0, 0.0], [0.0, 1.0, 0.0]]),
            "surface_point[]" => json!([{"face": 0, "weights": [0.2, 0.3, 0.5]}]),
            "number | number[2]" => json!([1.0, 0.5]),
            "section[]" => json!([{"points": [[0, 0], [1, 0], [0, 1]]}, {"y": 1}]),
            "joint[]" => {
                json!([{"name": "a", "head": [0, 0, 0]}, {"name": "b", "parent": "a", "head": [0, 1, 0], "tail": [0, 2, 0]}])
            }
            "light[]" => json!([{"type": "sun", "direction": [0.0, 0.0, -1.0], "strength": 2.0}, {"type": "point", "position": [0.0, 0.0, 2.0]}]),
            "collider_motion[]" => json!([{"object": "x", "keys": [{"frame": 0}, {"frame": 4, "rotate": [0.0, 10.0, 0.0], "translate": [0.1, 0.0, 0.0]}]}]),
            "motion_key[]" => json!([{"frame": 0}, {"frame": 4, "rotate": [0.0, 10.0, 0.0]}]),
            "cloth_region[]" => json!([{"select": {"tag": "front"}, "bend_scale": 20.0, "stretch_scale": 4.0}]),
            "cloth_target_region[]" => json!([{"select": {"tag": "front"}, "weight": 0.5}]),
            "lattice_point[]" => json!([{"index": [1, 0, 1], "offset": [0.0, 0.2, 0.0]}]),
            "spline[]" => json!([{"points": [[0, 0, 0], [1, 1, 0], [2, 0, 0]], "handles": ["auto", "vector", "auto"]}, {"type": "nurbs", "points": [[0, 0, 0], [1, 0, 0]], "order": 3}]),
            "curve_point[]" => json!([{"index": 1, "offset": [0, 0.5, 0]}]),
            "modifier" => json!({"type": "subdivide"}),
            "modifier[]" => json!([{"type": "subdivide"}]),
            "number | number[3]" => json!(2.0),
            "string | number[3]" => json!([0.0, 0.0, 0.0]),
            "base64" => json!("AA=="),
            "number[4]" => json!([0.0, 0.0, 0.0, 1.0]),
            "number[3|4]" => json!([0.5, 0.5, 0.5]),
            "number[3|4][]" => json!([[0.0, 0.0, 0.0], [1.0, 1.0, 1.0, 1.0]]),
            "object" => json!({}),
            "modifier keys" => json!({"enabled": true}),
            "recipe" => json!({"size": 8}),
            "joint rotations" => json!({"a": [0.0, 0.0, 30.0]}),
            "joint transforms" => json!({"a": {"euler": [0.0, 0.0, 30.0], "translation": [0.0, 0.1, 0.0]}}),
            "name weights" => json!({"a": 0.5}),
            "constraint" => json!({"type": "ik", "target": "x"}),
            "constraint keys" => json!({"influence": 0.5}),
            "joint limits" => json!({"a": {"x": [0.0, 90.0]}}),
            "selector" => json!({"all": true}),
            "edge_selector" => json!({"edges": "boundary"}),
            "band_shape" => json!({"oval": [0.095, 0.11]}),
            "sewing_pattern" => json!({
                "panels": [{"name": "a", "edges": [
                    {"name": "bottom", "points": [[0.0, 0.0], [0.1, 0.0]]},
                    {"name": "side", "points": [[0.1, 0.0], [0.0, 0.1]]},
                    {"name": "back", "points": [[0.0, 0.1], [0.0, 0.0]]}
                ]}],
                "seams": []
            }),
            t => panic!("type {t:?} is not in TYPES' sample list"),
        }
    }

    fn minimal(spec: &OpSpec) -> Value {
        let ex: Value = serde_json::from_str(spec.example).unwrap();
        let mut m = Map::new();
        m.insert("op".into(), json!(spec.op));
        for f in spec.fields.iter().filter(|f| f.required) {
            let v = ex
                .get(f.name)
                .unwrap_or_else(|| panic!("{}: example lacks required {}", spec.op, f.name));
            m.insert(f.name.into(), v.clone());
        }
        Value::Object(m)
    }

    fn with(base: &Value, k: &str, v: Value) -> Value {
        let mut b = base.clone();
        b[k] = v;
        b
    }

    #[test]
    fn schema_covers_every_op_once_in_order() {
        let ops: Vec<&str> = OPS.iter().map(|s| s.op).collect();
        assert_eq!(ops, ALL_OPS, "OPS must list ALL_OPS, in order");
        for s in OPS {
            assert!(!s.summary.is_empty(), "{}: empty summary", s.op);
            let names: Vec<&str> = s.fields.iter().map(|f| f.name).collect();
            let set: BTreeSet<&str> = names.iter().copied().collect();
            assert_eq!(set.len(), names.len(), "{}: duplicate field", s.op);
        }
    }

    #[test]
    fn schema_fields_match_the_parser() {
        let types: BTreeSet<&str> = TYPES.iter().map(|t| t.0).collect();
        for spec in OPS {
            let op = spec.op;
            let declared: BTreeSet<String> =
                spec.fields.iter().map(|f| f.name.to_string()).collect();
            assert_eq!(
                declared,
                parser_fields(op),
                "{op}: schema fields differ from the fields the parser accepts"
            );
            let ex: Value = serde_json::from_str(spec.example)
                .unwrap_or_else(|e| panic!("{op}: example is not JSON: {e}"));
            let cmd = parse(&ex).unwrap_or_else(|e| panic!("{op}: example: {e}"));
            assert_eq!(cmd.op_name(), op);

            let min = minimal(spec);
            parse(&min).unwrap_or_else(|e| {
                panic!("{op}: only the required fields should parse ({min}): {e}")
            });
            for f in spec.fields {
                assert_eq!(
                    f.ty == "object",
                    !f.children.is_empty(),
                    "{op}.{}: object fields list their keys",
                    f.name
                );
                if !f.children.is_empty() {
                    let e = parse(&with(&min, f.name, json!({"__schema_probe__": 0})))
                        .expect_err("nested unknown key rejected");
                    let want: BTreeSet<String> =
                        f.children.iter().map(|c| c.name.to_string()).collect();
                    assert_eq!(
                        expected_names(&e),
                        want,
                        "{op}.{}: nested keys differ from the parser",
                        f.name
                    );
                    for c in f.children {
                        assert!(
                            !c.required,
                            "{op}.{}.{}: nested required not checked",
                            f.name, c.name
                        );
                        let mut v = json!({});
                        v[c.name] = match c.default {
                            Some(d) => serde_json::from_str(d).unwrap(),
                            None => c
                                .enum_values
                                .first()
                                .map_or_else(|| sample(c.ty), |e| json!(e)),
                        };
                        parse(&with(&min, f.name, v))
                            .unwrap_or_else(|e| panic!("{op}.{}.{}: {e}", f.name, c.name));
                    }
                }
                assert!(
                    types.contains(f.ty),
                    "{op}.{}: unknown type {}",
                    f.name,
                    f.ty
                );
                if f.required {
                    let mut m = min.clone();
                    m.as_object_mut().unwrap().remove(f.name);
                    let e = parse(&m).expect_err(&format!(
                        "{op}.{} is marked required but the parser accepts it missing",
                        f.name
                    ));
                    assert!(e.contains("missing field"), "{op}.{}: {e}", f.name);
                } else {
                    let v = f.enum_values.first().map_or_else(
                        || sample(f.ty),
                        |e| {
                            if f.ty == "string[]" {
                                json!([e])
                            } else {
                                json!(e)
                            }
                        },
                    );
                    parse(&with(&min, f.name, v.clone())).unwrap_or_else(|e| {
                        panic!("{op}.{}: a {} value ({v}) should parse: {e}", f.name, f.ty)
                    });
                    if !f.enum_values.is_empty() && f.ty != "string[]" {
                        // and a sample of the declared type, for unions.
                        if f.ty.contains('|') {
                            parse(&with(&min, f.name, sample(f.ty)))
                                .unwrap_or_else(|e| panic!("{op}.{}: {e}", f.name));
                        }
                    }
                }
                if let Some(d) = f.default {
                    let dv: Value = serde_json::from_str(d)
                        .unwrap_or_else(|e| panic!("{op}.{} default {d}: {e}", f.name));
                    parse(&with(&min, f.name, dv))
                        .unwrap_or_else(|e| panic!("{op}.{} default {d}: {e}", f.name));
                }
                if !f.enum_values.is_empty() {
                    for &val in f.enum_values {
                        let v = if f.ty == "string[]" {
                            json!([val])
                        } else {
                            json!(val)
                        };
                        parse(&with(&min, f.name, v))
                            .unwrap_or_else(|e| panic!("{op}.{} = {val}: {e}", f.name));
                    }
                    let bogus = if f.ty == "string[]" {
                        json!(["__bogus__"])
                    } else {
                        json!("__bogus__")
                    };
                    let e = parse(&with(&min, f.name, bogus))
                        .expect_err(&format!("{op}.{}: accepts any string", f.name));
                    if e.contains("unknown variant") {
                        let want: BTreeSet<String> =
                            f.enum_values.iter().map(|s| s.to_string()).collect();
                        assert_eq!(
                            expected_names(&e),
                            want,
                            "{op}.{}: enum differs from the parser's variants",
                            f.name
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn modifier_types_match_the_parser() {
        use crate::modifiers::ModifierEntry;
        let e = serde_json::from_value::<ModifierEntry>(json!({"type": "__bogus__"}))
            .expect_err("unknown type rejected")
            .to_string();
        let declared: BTreeSet<String> = MODIFIER_TYPES.iter().map(|m| m.ty.to_string()).collect();
        assert_eq!(
            expected_names(&e),
            declared,
            "modifier types differ from the parser"
        );
        let types: BTreeSet<&str> = TYPES.iter().map(|t| t.0).collect();
        for m in MODIFIER_TYPES {
            let ty = m.ty;
            let e =
                serde_json::from_value::<ModifierEntry>(json!({"type": ty, "__schema_probe__": 0}))
                    .expect_err("unknown field rejected")
                    .to_string();
            let mut parser = expected_names(&e);
            parser.remove("type");
            let names: BTreeSet<String> = m.fields.iter().map(|f| f.name.to_string()).collect();
            assert_eq!(
                names, parser,
                "modifier {ty}: fields differ from the parser"
            );
            let ex: Value = serde_json::from_str(m.example).unwrap();
            assert_eq!(ex["type"], ty);
            serde_json::from_value::<ModifierEntry>(ex.clone())
                .unwrap_or_else(|e| panic!("modifier {ty}: example: {e}"));
            let mut min = json!({"type": ty, "enabled": false});
            for f in m.fields.iter().filter(|f| f.required) {
                min[f.name] = ex
                    .get(f.name)
                    .cloned()
                    .unwrap_or_else(|| panic!("modifier {ty}: example lacks {}", f.name));
            }
            serde_json::from_value::<ModifierEntry>(min.clone())
                .unwrap_or_else(|e| panic!("modifier {ty}: required only: {e}"));
            for f in m.fields {
                assert!(
                    types.contains(f.ty),
                    "modifier {ty}.{}: type {}",
                    f.name,
                    f.ty
                );
                let mut v = min.clone();
                if f.required {
                    v.as_object_mut().unwrap().remove(f.name);
                    let e = serde_json::from_value::<ModifierEntry>(v)
                        .expect_err(&format!("modifier {ty}.{} required", f.name))
                        .to_string();
                    assert!(e.contains("missing field"), "{e}");
                    continue;
                }
                v[f.name] = match (f.default, f.enum_values.first()) {
                    (Some(d), _) => serde_json::from_str(d).unwrap(),
                    (None, Some(e)) => json!(e),
                    (None, None) => sample(f.ty),
                };
                serde_json::from_value::<ModifierEntry>(v)
                    .unwrap_or_else(|e| panic!("modifier {ty}.{}: {e}", f.name));
                for &val in f.enum_values {
                    let mut v = min.clone();
                    // A list of names (lock, normal_axes) takes each as a
                    // one-element list.
                    v[f.name] = if f.ty.ends_with("[]") { json!([val]) } else { json!(val) };
                    serde_json::from_value::<ModifierEntry>(v)
                        .unwrap_or_else(|e| panic!("modifier {ty}.{} = {val}: {e}", f.name));
                }
            }
        }
    }

    #[test]
    fn constraint_keys_match_the_parser() {
        let parse =
            |v: Value| serde_json::from_value::<crate::command::ConstraintArg>(v).map_err(|e| e.to_string());
        let e = parse(json!({"__schema_probe__": 0})).expect_err("unknown key rejected");
        let declared: BTreeSet<String> = CONSTRAINT_FIELDS
            .iter()
            .map(|f| f.name.to_string())
            .collect();
        assert_eq!(expected_names(&e), declared);
        for f in CONSTRAINT_FIELDS {
            let list = f.ty == "string[]";
            let mut values = vec![match f.default {
                Some(d) => serde_json::from_str(d).unwrap(),
                None if !f.enum_values.is_empty() => {
                    let v = json!(f.enum_values[0]);
                    if list {
                        json!([v])
                    } else {
                        v
                    }
                }
                None => sample(f.ty),
            }];
            values.extend(
                f.enum_values
                    .iter()
                    .map(|e| if list { json!([e]) } else { json!(e) }),
            );
            for v in values {
                parse(json!({ f.name: v })).unwrap_or_else(|e| panic!("{}: {e}", f.name));
            }
            if !f.enum_values.is_empty() {
                let bogus = if list {
                    json!(["__bogus__"])
                } else {
                    json!("__bogus__")
                };
                let e = parse(json!({ f.name: bogus })).expect_err("any string accepted");
                let want: BTreeSet<String> = f.enum_values.iter().map(|s| s.to_string()).collect();
                assert_eq!(expected_names(&e), want, "{}", f.name);
            }
        }
        // Every type lists its keys, and no key is without a type.
        let s = constraint_schema();
        let mut used: BTreeSet<String> = ["type", "influence", "mute"].map(String::from).into();
        for t in CONSTRAINT_FIELDS[0].enum_values {
            let keys = s["types"][*t]
                .as_array()
                .unwrap_or_else(|| panic!("{t}: no keys"));
            used.extend(keys.iter().map(|k| k.as_str().unwrap().to_string()));
        }
        assert_eq!(used, declared);
    }

    #[test]
    fn selector_keys_match_the_parser() {
        let probe = json!({"__schema_probe__": 0});
        let e = serde_json::from_value::<SelectorWire>(probe)
            .expect_err("unknown key rejected")
            .to_string();
        let parser = expected_names(&e);
        let mut declared = BTreeSet::new();
        for k in SELECTOR_KEYS {
            declared.insert(k.key.to_string());
            for o in k.options {
                declared.insert(o.name.to_string());
            }
            let v: Value = serde_json::from_str(k.example).unwrap();
            serde_json::from_value::<Selector>(v)
                .unwrap_or_else(|e| panic!("selector {}: example: {e}", k.key));
            let cmd = json!({"op":"select","object":"a","select": serde_json::from_str::<Value>(k.example).unwrap()});
            parse(&cmd).unwrap();
        }
        assert_eq!(declared, parser, "selector keys differ from the parser");
    }

    #[test]
    fn edge_selector_keys_match_the_parser() {
        let e = serde_json::from_value::<EdgeSelectWire>(json!({"__schema_probe__": 0}))
            .expect_err("unknown key rejected")
            .to_string();
        let parser = expected_names(&e);
        let mut declared = BTreeSet::new();
        for k in EDGE_SELECTOR_KEYS {
            declared.insert(k.key.to_string());
            for o in k.options {
                declared.insert(o.name.to_string());
            }
            let v: Value = serde_json::from_str(k.example).unwrap();
            serde_json::from_value::<EdgeSelect>(v.clone())
                .unwrap_or_else(|e| panic!("edge selector {}: example: {e}", k.key));
            parse(&json!({"op":"bevel","object":"a","width":0.1,"select":v})).unwrap();
        }
        assert_eq!(
            declared, parser,
            "edge selector keys differ from the parser"
        );
        let e = serde_json::from_value::<EdgeSelect>(json!({"edges": "__bogus__"}))
            .expect_err("unknown rule rejected")
            .to_string();
        let rules: BTreeSet<String> = EDGE_RULES.iter().map(|s| s.to_string()).collect();
        assert_eq!(
            expected_names(&e),
            rules,
            "edges rules differ from the parser"
        );
        for ex in edge_selector_schema()["examples"].as_array().unwrap() {
            serde_json::from_value::<EdgeSelect>(ex.clone()).unwrap();
        }
    }

    #[test]
    fn error_codes_are_unique_and_complete() {
        let codes = error_codes();
        let list = codes.as_array().unwrap();
        let set: BTreeSet<&str> = list.iter().map(|c| c["code"].as_str().unwrap()).collect();
        assert_eq!(set.len(), list.len());
        assert!(set.contains("nothing_to_undo") && set.contains("nothing_to_redo"));
        assert!(set.contains("face_not_found"));
        let ff = list.iter().find(|c| c["code"] == "face_not_found").unwrap();
        let mut f: Vec<&str> = ff["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap())
            .collect();
        f.sort_unstable();
        assert_eq!(f, ["face", "face_slots", "faces", "object"]);
    }

    #[test]
    fn ops_schema_is_complete_json() {
        let s = ops_schema();
        let off = s["unavailable_ops"].as_array().map_or(0, Vec::len);
        assert_eq!(s["ops"].as_array().unwrap().len() + off, ALL_OPS.len());
        for o in s["unavailable_ops"].as_array().into_iter().flatten() {
            let op = o["op"].as_str().unwrap();
            assert_eq!(o["feature"].as_str(), unavailable_feature(op));
        }
        // Every feature-gated op is a real op.
        for (op, _) in FEATURE_GATED_OPS {
            assert!(ALL_OPS.contains(op), "{op}");
        }
        let ex = s["ops"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["op"] == "extrude")
            .unwrap();
        assert_eq!(ex["fields"][2]["name"], "distance");
        assert_eq!(ex["fields"][2]["required"], true);
        assert_eq!(
            s["selector"]["exactly_one_of"].as_array().unwrap().len(),
            10
        );
        assert_eq!(
            s["edge_selector"]["exactly_one_of"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
    }
}
