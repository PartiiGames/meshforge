//! `meshforge make`: a recipe in, a finished game model out: the GLB, a far
//! version, a picture and the check result. The engine of an agent's
//! `make_model` tool. Everything is built in memory first; files are written
//! only when all of it worked.
//!
//! A recipe may be written by a model from a stranger's words, so it names
//! no file: nothing in it is read from or written to disk (`refuse_files`).

use crate::check::{self, failed, Budget, Examined, Far, Near, Repairs};
use crate::error::{CliError, CliResult};
use crate::hints::{error_in_recipe, in_recipe, RecipeEnv};
use crate::load::{self, Format, ModelFile};
use crate::wall::{self, Answer};
use crate::{render, run, Out};
use meshforge::command::{schema, ObjectContent, Pictures, Session, SessionObject, SharedMesh};
use meshforge::io::gltf;
use meshforge::io::image::sniff;
use meshforge::ops::AssetKind;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const RECIPE_HINT: &str = "a recipe is {\"kind\":\"barrel\"} plus that kind's fields ('meshforge ops asset' lists kinds and fields; for {\"kind\":\"car\"} or {\"kind\":\"vehicle\"}, 'meshforge ops vehicle'; for {\"kind\":\"dog\"}, {\"kind\":\"cat\"}, {\"kind\":\"fox\"} or {\"kind\":\"animal\"}, 'meshforge ops animal'), or {\"commands\":[...]} ('meshforge ops' lists them); both take \"name\", \"budget\" and \"seed\"";

/// [`RECIPE_HINT`] for `--agent`, whose reader has no command line.
fn agent_hint() -> String {
    let assets = AssetKind::ALL.iter().map(|k| k.name());
    let kinds = assets.chain(KINDS.iter().map(|k| k.kind));
    format!(
        "a recipe is {{\"kind\":\"barrel\"}} plus that kind's fields, or {{\"commands\":[...]}} for anything else; both take \"name\", \"budget\" and \"seed\". Kinds: {}. {}",
        kinds.collect::<Vec<_>>().join(", "),
        car_styles()
    )
}

fn bad(m: impl Into<String>) -> CliError {
    CliError::command("recipe", m).hint(RECIPE_HINT)
}

// What one recipe may take. Beyond any of these: exit 1, nothing written.
// The first three are known before the work starts; the last two stop
// whatever the others miss.
/// Faces of all objects together.
const MAX_ALL_FACES: u64 = 400_000;
/// Pixels of the images made by generate_texture, bake_* and hair_fur, and
/// of those loaded or imported (two of 4096 x 4096).
const MAX_PIXELS: u64 = 1 << 25;
/// Rays of the bake_* commands (a 1024 image at 128 a pixel).
const MAX_RAYS: u64 = 1 << 27;
/// Time for everything, unless `--max-seconds` says otherwise.
pub const MAX_SECONDS: u64 = 60;
/// Resident memory, KiB (Linux only, where the process can read its own).
const MAX_RSS_KIB: u64 = 2 << 20;
/// The same with `--agent`: 900 MB. Tools commonly end a process at 1 GB,
/// which would lose the reason.
const AGENT_RSS_KIB: u64 = 900_000_000 / 1024;
/// With `--agent`: pixels of one image, so that what is allowed fits into
/// that memory. Making one takes up to 70 bytes a pixel (`generate_texture`),
/// 125 for a `bake_lightmap` with `denoise`.
const AGENT_IMAGE_PIXELS: u64 = 2048 * 2048;
/// The same for all images together, [`MAX_PIXELS`] without it.
const AGENT_PIXELS: u64 = 1 << 24;
/// Memory for making one image of a texture recipe with many fields.
const AGENT_TEXTURE_BYTES: u64 = 450_000_000;
/// Seconds for trying fixes, after the model is written.
const TRIAL_SECONDS: u64 = 20;

/// A file name from any text: letters, digits, `-` and `_`.
fn file_name(s: &str) -> CliResult<String> {
    let mut out = String::new();
    for c in s.trim().chars().take(64) {
        if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
    }
    let out = out.trim_end_matches('_');
    let refuse = |why: &str| {
        let mut e = bad(format!(
            "name '{}' {why}",
            s.chars().take(64).collect::<String>()
        ));
        e.fields.insert("field".into(), json!("name"));
        Err(e)
    };
    if out.is_empty() {
        return refuse("has no letter a-z or digit to name the files with");
    }
    if out.to_ascii_lowercase().ends_with("_far") {
        return refuse("ends in _far, which is how the far version of another model is named");
    }
    // The only file whose name does not start with the model's.
    if out.eq_ignore_ascii_case("creature") {
        return refuse("would write its result over creature.json, which describes an animal")
            .map_err(|e: CliError| e.hint("take another name, such as \"name\":\"my_creature\""));
    }
    Ok(out.into())
}

/// A recipe kind that is an op of its own; every other kind is an `asset`.
struct Kind {
    kind: &'static str,
    op: &'static str,
    budget: &'static str,
    /// A field of the op this kind stands for, and its value.
    sets: Option<(&'static str, &'static str)>,
}

/// The kind named like its op and its budget.
const fn of_op(name: &'static str) -> Kind {
    Kind {
        kind: name,
        op: name,
        budget: name,
        sets: None,
    }
}

/// Another name for one form of `op`: `sets` is the field that makes it so.
const fn alias(kind: &'static str, op: &'static str, sets: (&'static str, &'static str)) -> Kind {
    Kind {
        kind,
        op,
        budget: op,
        sets: Some(sets),
    }
}

/// One line per kind made by another op than `asset`. The kind's other
/// fields go to the op as they are.
const KINDS: &[Kind] = &[
    of_op("vehicle"),
    of_op("animal"),
    // A plain "car" is the saloon; its "style" may say another vehicle.
    alias("car", "vehicle", ("style", "car")),
    alias("dog", "animal", ("species", "dog")),
    alias("cat", "animal", ("species", "cat")),
    alias("fox", "animal", ("species", "fox")),
];

/// What a car can be: whoever asks for a bus finds it here.
fn car_styles() -> String {
    let all = meshforge::ops::VehicleStyle::ALL.map(|s| s.name());
    format!("A car's \"style\": {}", all.join(", "))
}

/// The kinds on offer besides the assets, for a hint.
fn listed_kinds() -> String {
    let names: Vec<String> = KINDS.iter().map(|k| format!("\"{}\"", k.kind)).collect();
    format!("{}. {}", names.join(", "), car_styles())
}

/// The command `kind` starts as, and its default budget.
fn route(kind: &str, table: &[Kind]) -> (Value, &'static str) {
    match table.iter().find(|k| k.kind == kind) {
        Some(k) => {
            let mut c = json!({"op": k.op});
            if let Some((field, value)) = k.sets {
                c[field] = json!(value);
            }
            (c, k.budget)
        }
        None => (json!({"op": "asset", "kind": kind}), "prop"),
    }
}

/// Keys that name a file when their value is a string (`sweep` and `pipe`
/// take a `path` of points).
const FILE_KEYS: &[&str] = &["path", "uri", "url", "file", "filename", "dir", "folder"];

/// Refuses a command that names a file, at any depth.
fn refuse_files(command: usize, op: &str, at: &str, v: &Value) -> CliResult<()> {
    let children: Vec<(String, &Value)> = match v {
        Value::Object(o) => {
            for (k, v) in o {
                if v.is_string() && FILE_KEYS.contains(&k.as_str()) {
                    let field = format!("{at}{k}");
                    let mut e = CliError::command(
                        "file_access",
                        format!("command {command} ({op}): a recipe cannot use files, so \"{field}\" is refused"),
                    )
                    .hint(match op {
                        "load_image" => "send the image's bytes as base64 in \"data\", or make one with {\"op\":\"generate_texture\",\"preset\":\"wood\"}",
                        "load_font" => "send the font's bytes as base64 in \"data\", or leave font out for the built-in one",
                        _ => "leave it out; make writes the files itself",
                    });
                    e.body.insert("failed_index".into(), json!(command));
                    e.fields.insert("field".into(), json!(field));
                    return Err(e);
                }
            }
            o.iter().map(|(k, v)| (format!("{at}{k}."), v)).collect()
        }
        Value::Array(a) => a
            .iter()
            .enumerate()
            .map(|(i, v)| (format!("{}[{i}].", at.trim_end_matches('.')), v))
            .collect(),
        _ => return Ok(()),
    };
    children
        .into_iter()
        .try_for_each(|(at, v)| refuse_files(command, op, &at, v))
}

/// Whether `op` writes a file, which `make` does itself.
fn is_export(op: &str) -> bool {
    op.starts_with("export_") && schema::op_spec(op).is_some()
}

fn refuse_export(command: usize, op: &str) -> CliError {
    let mut e = CliError::command(
        "file_access",
        format!("command {command} ({op}): a recipe cannot write files; make writes the model itself"),
    )
    .hint(format!(
        "leave {op} out: the .glb, its far version, the picture and the check result are written anyway"
    ));
    e.body.insert("failed_index".into(), json!(command));
    e
}

/// The first text in `v` that is a file's bytes (`data:...;base64,...`), by
/// field.
fn data_uri(at: &str, v: &Value) -> Option<String> {
    match v {
        Value::String(s) => {
            let head: String = s.chars().take(200).collect();
            let bytes = head.trim_start().starts_with("data:") && head.contains(";base64,");
            bytes.then(|| at.to_string())
        }
        Value::Array(a) => {
            let mut a = a.iter().enumerate();
            a.find_map(|(i, v)| data_uri(&format!("{at}[{i}]"), v))
        }
        Value::Object(o) => o.iter().find_map(|(k, v)| match at {
            "" => data_uri(k, v),
            _ => data_uri(&format!("{at}.{k}"), v),
        }),
        _ => None,
    }
}

/// Refuses a command that takes or carries the bytes of a file
/// (`--agent`): a model cannot write them, and they fill its reply.
fn refuse_bytes(command: usize, op: &str, c: &Value) -> CliResult<()> {
    let takes = schema::op_spec(op).and_then(|o| o.fields.iter().find(|f| f.ty == "base64"));
    let file = FILE_KEYS.iter().find(|k| c[**k].is_string());
    let (code, field, why) = match (takes, data_uri("", c)) {
        (Some(f), _) if !c[f.name].is_null() => (
            "raw_data",
            f.name.to_string(),
            "is the bytes of a file, which a recipe cannot carry here",
        ),
        (Some(_), _) if file.is_some() => (
            "file_access",
            file.unwrap_or(&"").to_string(),
            "names a file, which a recipe cannot use",
        ),
        (Some(f), _) => (
            "raw_data",
            f.name.to_string(),
            "would be the bytes of a file, which a recipe cannot carry here",
        ),
        (None, Some(field)) => (
            "raw_data",
            field,
            "is the bytes of a file, which a recipe cannot carry here",
        ),
        (None, None) => return Ok(()),
    };
    let mut e = CliError::command(code, format!("command {command} ({op}): \"{field}\" {why}"))
    .hint(match op {
        "load_image" => "leave load_image out and make the image with {\"op\":\"generate_texture\",\"preset\":\"wood\"}",
        "load_font" => "leave load_font and \"font\" out: create_text has a font of its own",
        _ if op.starts_with("import_") => "build the shape with commands, or start from a ready-made one such as {\"op\":\"asset\",\"kind\":\"barrel\"}",
        _ => "leave it out; {\"op\":\"generate_texture\",\"preset\":\"wood\"} makes an image",
    });
    e.body.insert("failed_index".into(), json!(command));
    e.fields.insert("field".into(), json!(field));
    Err(e)
}

/// Work a command asks for, from its fields alone: pixels made, rays shot.
/// `objects`: how many a lightmap bake may cover.
fn texture_work(c: &Value, objects: u64) -> (u64, u64) {
    let n = |k: &str, or: u64| c[k].as_u64().unwrap_or(or);
    let size = |or: u64| n("size", or);
    match c["op"].as_str().unwrap_or("") {
        "generate_texture" => {
            let s = size(c["recipe"]["size"].as_u64().unwrap_or(1024));
            // "size" sets both sides.
            let high = c["recipe"]["height_px"].as_u64();
            let high = high.filter(|_| c["size"].is_null());
            (s.saturating_mul(high.unwrap_or(s)), 0)
        }
        // The coat, always this size.
        "animal" => (1024 * 1024, 0),
        // Its two pictures.
        "vehicle" => (1024 * 1024 + 256 * 256, 0),
        "hair_fur" => {
            let s = c["texture"]["size"].as_u64().unwrap_or(256);
            // The shells' image and the fins', half as high.
            (s.saturating_mul(s.saturating_add((s / 2).max(16))), 0)
        }
        "hair_cards" => (card_pixels(c).saturating_mul(3), 0),
        op if op.starts_with("bake_") => {
            let lightmap = op == "bake_lightmap";
            let s = size(if lightmap { 512 } else { 1024 });
            let px = n("width", s).saturating_mul(n("height", s));
            let (images, rays) = match op {
                "bake_lightmap" => {
                    let named = c["objects"].as_array().map(|a| a.len() as u64);
                    (named.unwrap_or(objects).max(1), 1 + n("bounces", 3))
                }
                "bake_ao" | "bake_thickness" => (1, 1),
                _ => (1, 0),
            };
            let samples = if op == "bake_normal" { 1 } else { 64 };
            let px = px.saturating_mul(images);
            let rays = px
                .saturating_mul(n("samples", samples))
                .saturating_mul(rays.max(1));
            (px, if op == "bake_curvature" { 0 } else { rays })
        }
        _ => (0, 0),
    }
}

/// How to have many vehicles with the pictures of one.
const CAR_COPIES: &str = "each vehicle brings pictures of its own. Build one, and copy its five objects, which share them: {\"op\":\"duplicate\",\"object\":\"body\",\"name\":\"body_2\",\"translate\":[3,0,0]}, the same for wheel_front_left, wheel_front_right, wheel_rear_left and wheel_rear_right, then {\"op\":\"parent\",\"objects\":[\"wheel_front_left_2\",\"wheel_front_right_2\",\"wheel_rear_left_2\",\"wheel_rear_right_2\"],\"to\":\"body_2\"}";
/// The same for animals.
const ANIMAL_COPIES: &str = "each animal brings a picture of its own. Build one, and copy it, which shares it: {\"op\":\"duplicate\",\"object\":\"dog\",\"name\":\"dog_2\",\"translate\":[1,0,0]}";

fn too_much(what: String, hint: &str) -> CliError {
    CliError::command("too_much_work", what).hint(hint)
}

/// Pixels of each of the three images that `hair_cards` with "bake" makes.
fn card_pixels(c: &Value) -> u64 {
    if !c["bake"].is_object() {
        return 0;
    }
    let side = |i: usize, or: u64| c["bake"]["size"][i].as_u64().unwrap_or(or);
    side(0, 1024).saturating_mul(side(1, 512))
}

/// Pixels of the largest image a command makes.
fn image_pixels(c: &Value) -> u64 {
    let square = |s: &Value, or: u64| s.as_u64().unwrap_or(or).saturating_pow(2);
    match c["op"].as_str().unwrap_or("") {
        "bake_lightmap" => square(&c["size"], 512),
        "hair_fur" => square(&c["texture"]["size"], 256),
        "hair_cards" => card_pixels(c),
        _ => texture_work(c, 1).0,
    }
}

/// About how much memory the texture recipe of a command takes, if it has
/// one that can be read; an error in it is for the command to tell.
fn texture_bytes(c: &Value) -> Option<u64> {
    use meshforge::texture::{cost, Recipe};
    let mut r: Recipe = serde_json::from_value(c.get("recipe")?.clone()).ok()?;
    if let Some(s) = c["size"].as_u64() {
        r.size = u32::try_from(s).ok()?;
        r.height_px = None;
    }
    // On a surface it takes two more buffers per field, and some.
    let more = if c["projection"] == "triplanar" { 2 } else { 1 };
    Some(cost(&r, None).ok()?.bytes.saturating_mul(more))
}

/// Refuses a recipe that lifts the limits, or asks for more texture work
/// than [`MAX_PIXELS`] and [`MAX_RAYS`].
fn refuse_work(commands: &[Value], agent: bool) -> CliResult<()> {
    let most = if agent { AGENT_PIXELS } else { MAX_PIXELS };
    let (mut px, mut rays) = (0u64, 0u64);
    // At most how many objects there are: what makes one names no object.
    let made = |c: &&Value| c["object"].is_null() || c["op"] == json!("duplicate");
    let objects = commands.iter().filter(made).count() as u64;
    for (i, c) in commands.iter().enumerate() {
        let op = c["op"].as_str().unwrap_or("?");
        let fail = |mut e: CliError| {
            e.body.insert("failed_index".into(), json!(i));
            Err(e)
        };
        if op == "set_limits" {
            return fail(too_much(
                format!("command {i} (set_limits): a recipe cannot change its limits"),
                "leave set_limits out, and build with fewer faces",
            ));
        }
        let (p, r) = texture_work(c, objects);
        px = px.saturating_add(p);
        rays = rays.saturating_add(r);
        if agent && image_pixels(c) > AGENT_IMAGE_PIXELS {
            return fail(too_much(
                format!(
                    "command {i} ({op}): the image is too big: at most 2048 x 2048 pixels each"
                ),
                "set \"size\" to 1024, which is plenty for a game model (at most 2048)",
            ));
        }
        if agent && op == "generate_texture" && texture_bytes(c) > Some(AGENT_TEXTURE_BYTES) {
            return fail(too_much(
                format!(
                    "command {i} ({op}): this texture recipe takes too much memory at its size"
                ),
                "set \"size\" to 1024, or use fewer fields in the recipe",
            ));
        }
        if px > most {
            let what = if agent {
                format!("command {i} ({op}): the recipe's images are too many: at most {most} pixels in all, which is sixteen of 1024 x 1024")
            } else {
                format!(
                    "command {i} ({op}): the recipe's images have more than {most} pixels in all"
                )
            };
            // Their pictures have one size, which no field changes.
            let copy = match op {
                "vehicle" => Some(CAR_COPIES),
                "animal" => Some(ANIMAL_COPIES),
                _ => None,
            };
            if let Some(hint) = copy {
                return fail(too_much(what, hint));
            }
            return fail(too_much(
                what,
                "make fewer or smaller images: 512 or 1024 is plenty for a game model, and several objects can use one (set_material with \"base_color_texture\")",
            ));
        }
        if rays > MAX_RAYS {
            return fail(too_much(
                format!("command {i} ({op}): the recipe's bakes need more than {MAX_RAYS} samples in all"),
                "bake smaller images (\"size\") or with fewer \"samples\"",
            ));
        }
    }
    Ok(())
}

/// Refuses a model that draws more faces than a recipe may make: linked
/// copies and instances are stored once, but drawn and checked one by one.
fn refuse_copies(s: &Session) -> CliResult<()> {
    let drawn = s.objects().iter().map(|o| o.world_faces());
    let drawn = drawn.fold(0, u64::saturating_add);
    if drawn > MAX_ALL_FACES {
        return Err(too_much(
            format!("the model draws {drawn} faces with its copies, more than {MAX_ALL_FACES}"),
            "use fewer copies, or a simpler mesh for them",
        ));
    }
    Ok(())
}

/// Refuses a model whose images (loaded, imported or made) are too big
/// together.
fn refuse_images(glb: &[u8]) -> CliResult<()> {
    let set = gltf::read_material_set(glb, None)
        .map_err(|e| CliError::command("internal", format!("cannot read the model back: {e}")))?;
    let px = set
        .images
        .iter()
        .filter_map(|i| sniff(i.data.as_ref()?))
        .fold(0u64, |n, h| {
            n.saturating_add(u64::from(h.width) * u64::from(h.height))
        });
    // A generated texture is up to three images: colour, normal, and one
    // for occlusion, roughness and metal.
    if px > 3 * MAX_PIXELS {
        return Err(too_much(
            format!(
                "the model's images have {px} pixels in all, more than {}",
                3 * MAX_PIXELS
            ),
            "use smaller images: 1024 pixels a side is plenty for a game model",
        ));
    }
    Ok(())
}

/// Refuses a model that points to images outside it: an imported file can
/// name them where `refuse_files` cannot see.
fn refuse_outside_images(glb: &[u8]) -> CliResult<()> {
    let set = gltf::read_material_set(glb, None)
        .map_err(|e| CliError::command("internal", format!("cannot read the model back: {e}")))?;
    match set
        .images
        .iter()
        .find(|i| i.data.is_none() && i.uri.is_some())
    {
        None => Ok(()),
        Some(i) => {
            let mut e = CliError::command(
                "file_access",
                format!("a recipe cannot use files, and image '{}' is outside the model", i.name),
            )
            .hint("import a file with its images inside it (.glb), or load them with load_image \"data\" (base64)");
            e.fields.insert("field".into(), json!("data"));
            Err(e)
        }
    }
}

#[derive(Clone)]
struct Recipe {
    name: String,
    budget: Budget,
    /// The budget as the caller gave it.
    budget_arg: Value,
    commands: Vec<Value>,
    /// One `asset` made from "kind" (errors then speak of the recipe).
    kind: bool,
    seed: Option<Value>,
    /// The commands as the caller sent them (errors show these).
    sent: Vec<Value>,
    /// `--agent`.
    agent: bool,
    /// Painted once for the model, its far version and the fixes tried.
    pictures: Pictures,
}

fn budget_of(v: Option<Value>, default: &str) -> CliResult<Budget> {
    let named = |n: &str| Budget::named(n);
    match v {
        None | Some(Value::Null) => Ok(named(default).expect("a known budget")),
        Some(Value::String(s)) => named(&s).ok_or_else(|| {
            bad(format!(
                "budget '{s}' is not one of {}",
                check::BUDGET_NAMES.join(", ")
            ))
        }),
        Some(Value::Object(o)) => {
            let mut limits = [None; 4];
            for (k, v) in &o {
                let i = ["triangles", "bytes", "texture", "materials"]
                    .iter()
                    .position(|x| x == k)
                    .ok_or_else(|| {
                        bad(format!(
                            "budget has no '{k}'; it takes triangles, bytes, texture, materials"
                        ))
                    })?;
                limits[i] = Some(
                    v.as_u64()
                        .ok_or_else(|| bad(format!("budget.{k} must be a whole number")))?,
                );
            }
            Ok(named(default).expect("a known budget").with(limits))
        }
        Some(_) => Err(bad("budget must be a name or an object of limits")),
    }
}

/// A budget for `--agent`: one of the names.
fn budget_name(v: &Option<Value>) -> CliResult<()> {
    let name = |s: &str| Budget::named(s).is_some();
    match v {
        None | Some(Value::Null) => Ok(()),
        Some(Value::String(s)) if name(s) => Ok(()),
        Some(v) => {
            let what = match v {
                Value::String(s) => format!("\"budget\" '{s}' is not one of"),
                _ => "\"budget\" must be a name:".to_string(),
            };
            let mut e = bad(format!("{what} {}", check::BUDGET_NAMES.join(", ")))
                .hint("leave \"budget\" out, or send \"prop\" (5,000 triangles, 1 MB), \"vehicle\" or \"animal\" (10,000 triangles, 2 MB)");
            e.fields.insert("field".into(), json!("budget"));
            Err(e)
        }
    }
}

#[cfg(test)]
fn parse(v: Value) -> CliResult<Recipe> {
    parse_for(v, false)
}

fn parse_for(v: Value, agent: bool) -> CliResult<Recipe> {
    let mut o = match v {
        Value::Object(o) => o,
        Value::Array(a) => Map::from_iter([("commands".to_string(), Value::Array(a))]),
        _ => return Err(bad("the recipe must be a JSON object")),
    };
    let text = |o: &mut Map<String, Value>, k: &str| -> CliResult<Option<String>> {
        match o.remove(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s)),
            Some(_) => Err(bad(format!("\"{k}\" must be a string"))),
        }
    };
    let name = text(&mut o, "name")?;
    let budget = o.remove("budget").filter(|b| !b.is_null());
    if agent {
        budget_name(&budget)?;
    }
    let seed = o.remove("seed").filter(|s| !s.is_null());
    if let Some(s) = &seed {
        if s.as_u64().is_none_or(|n| n > u64::from(u32::MAX)) {
            return Err(bad("\"seed\" must be a whole number from 0 to 4294967295"));
        }
    }
    let commands = o.remove("commands").filter(|c| !c.is_null());
    if o.get("kind").is_some_and(Value::is_null) {
        o.remove("kind");
    }
    match (o.get("kind").cloned(), commands) {
        (Some(_), Some(_)) => Err(bad("give \"kind\" or \"commands\", not both")),
        (None, None) => Err(bad("the recipe has no \"kind\" and no \"commands\"")),
        (Some(kind), None) => {
            let kind = kind
                .as_str()
                .ok_or_else(|| bad("\"kind\" must be a string"))?
                .to_string();
            // {"kind":"creature"} is told that there is no such kind.
            let from_kind = if kind == "creature" { "model" } else { &kind };
            let name = file_name(name.as_deref().unwrap_or(from_kind))?;
            if o.remove("far")
                .is_some_and(|f| !f.is_null() && f != json!(false))
            {
                return Err(bad(
                    "leave out \"far\": make writes the far version beside the model",
                ));
            }
            let (mut c, default) = route(&kind, KINDS);
            // A vehicle is several objects, which keep their plain names
            // (body, wheel_front_left): here the name is the files'.
            if c["op"] != json!("vehicle") {
                c["name"] = json!(name);
            }
            if let Some(c) = c.as_object_mut() {
                o.remove("op");
                o.remove("kind");
                // {"kind":"dog","species":"cat"}; a car's style is only where it starts.
                let fixed = |k: &str, v: &Value| k != "style" && c.get(k).is_some_and(|x| x != v);
                if let Some((k, _)) = o.iter().find(|(k, v)| fixed(k, v)) {
                    let mut e = bad(format!(
                        "kind \"{kind}\" already sets \"{k}\" to {}: leave \"{k}\" out",
                        c[k]
                    ));
                    e.fields.insert("field".into(), json!(k));
                    return Err(e);
                }
                c.extend(o);
            }
            Ok(Recipe {
                budget_arg: budget.clone().unwrap_or(json!(default)),
                budget: budget_of(budget, default)?,
                name,
                commands: vec![c],
                kind: true,
                seed,
                sent: Vec::new(),
                agent,
                pictures: Pictures::default(),
            })
        }
        (None, Some(c)) => {
            if let Some(k) = o.keys().next() {
                return Err(bad(format!(
                    "a recipe with \"commands\" has no field \"{k}\""
                )));
            }
            let commands = match c {
                Value::Array(a) => a,
                c @ Value::Object(_) => vec![c],
                _ => return Err(bad("\"commands\" must be a list of commands")),
            };
            Ok(Recipe {
                name: file_name(name.as_deref().unwrap_or("model"))?,
                budget_arg: budget.clone().unwrap_or(json!("prop")),
                budget: budget_of(budget, "prop")?,
                commands,
                kind: false,
                seed,
                sent: Vec::new(),
                agent,
                pictures: Pictures::default(),
            })
        }
    }
}

/// Refuses what a recipe may not do, before anything runs.
fn refuse(r: &Recipe) -> CliResult<()> {
    for (i, c) in r.commands.iter().enumerate() {
        let op = c.get("op").and_then(Value::as_str).unwrap_or("?");
        if is_export(op) {
            return Err(refuse_export(i, op));
        }
        if r.agent {
            refuse_bytes(i, op, c)?;
        }
        refuse_files(i, op, "", c)?;
    }
    refuse_work(&r.commands, r.agent)
}

/// Runs the recipe's commands in a new session.
fn build(r: &mut Recipe, warnings: &mut Vec<Value>) -> CliResult<Session> {
    if r.sent.is_empty() {
        r.sent = r.commands.clone();
    }
    refuse(r).map_err(|mut e| {
        if r.kind {
            // One command the caller never wrote.
            e.body.remove("failed_index");
            if let Some((_, m)) = e.message.split_once("): ") {
                e.message = m.to_string();
            }
        }
        e
    })?;
    // The seed goes to every command that takes one and has none.
    let mut seeded = vec![false; r.commands.len()];
    if let Some(seed) = &r.seed {
        for (c, s) in r.commands.iter_mut().zip(&mut seeded) {
            let takes = c
                .get("op")
                .and_then(Value::as_str)
                .and_then(schema::op_spec)
                .is_some_and(|o| o.fields.iter().any(|f| f.name == "seed"));
            // Of the assets only some kinds vary.
            let varies = c["op"] != json!("asset")
                || AssetKind::ALL
                    .iter()
                    .any(|k| c["kind"] == json!(k.name()) && k.fields().contains(&"seed"));
            if takes && varies && c.get("seed").is_none() {
                c["seed"] = seed.clone();
                *s = true;
            }
        }
    }
    loop {
        let mut s = Session::new();
        s.share_pictures(&r.pictures);
        crate::limits::apply(&mut s, None, Some(MAX_ALL_FACES));
        let batch = Value::Array(r.commands.clone());
        let mut reply = run::apply_reply(&mut s, &batch)?;
        if reply["ok"] == json!(true) {
            for x in reply["results"].as_array().into_iter().flatten() {
                warnings.extend(x["warnings"].as_array().into_iter().flatten().cloned());
            }
            if r.seed.is_some() && !seeded.contains(&true) {
                warnings.push(json!(
                    "\"seed\" changes nothing here: only shapes such as tree and rock vary with it"
                ));
            }
            return Ok(s);
        }
        // A command that takes no seed after all: they were ours, so drop
        // them, all at once.
        let at = reply["failed_index"].as_u64().unwrap_or(0) as usize;
        if reply["error"]["field"] == json!("seed") && seeded.get(at) == Some(&true) {
            for (c, s) in r.commands.iter_mut().zip(&mut seeded) {
                if std::mem::take(s) {
                    if let Some(c) = c.as_object_mut() {
                        c.remove("seed");
                    }
                }
            }
            continue;
        }
        error_in_recipe(&mut reply["error"], r.agent);
        let no_such_kind = reply["error"]["field"] == json!("kind");
        let sent = Value::Array(r.sent.clone());
        let mut e = run::api_failure(reply, &sent, r.kind, &RecipeEnv { agent: r.agent }, false);
        if r.kind {
            // One command the caller never wrote: no index, and the way out.
            e.body = Box::default();
            let h = e.hint.take().unwrap_or_default();
            let more = if no_such_kind {
                format!(" make also takes the kinds {}.", listed_kinds())
            } else {
                String::new()
            };
            e.hint = Some(format!(
                "{h} ('kind' and its fields go at the top of the recipe).{more} For anything without a kind, send {{\"commands\":[...]}}"
            ));
        } else if let Some(i) = e.body.get("failed_index").cloned() {
            e.body.insert(
                "note".into(),
                json!(format!(
                    "nothing was written; fix command {i} and send the recipe again"
                )),
            );
        }
        return Err(e);
    }
}

fn import(glb: &[u8], name: &str) -> CliResult<Session> {
    let f = ModelFile {
        path: format!("{name}.glb"),
        format: Format::Glb,
        bytes: glb.to_vec(),
    };
    let mut s = Session::new();
    // What the recipe made is within its limits; here it is triangles.
    crate::limits::apply(&mut s, Some(u64::MAX), Some(u64::MAX));
    load::load_own(&mut s, &f, name)?;
    Ok(s)
}

fn count(m: &meshforge::Mesh) -> u64 {
    let n: usize = m.faces().map(|f| m.face_degree(f).saturating_sub(2)).sum();
    n as u64
}

/// A mesh of a session, with everything that draws it.
struct Stored {
    /// An object that shows it (one it can be edited through, if any).
    object: String,
    /// Its triangles.
    triangles: u64,
    /// How many times it is drawn.
    copies: u64,
    /// Shared: this is where it is stored.
    shared: Option<*const SharedMesh>,
    /// Only sets of instances show it, and those cannot be edited.
    set: bool,
}

/// The meshes of a session, a shared one once.
fn stored(s: &Session) -> Vec<Stored> {
    let mut out: Vec<Stored> = Vec::new();
    let shown = s.objects().iter();
    for o in shown.filter(|o| !o.hidden && !o.is_node_only() && o.curve().is_none()) {
        let (shared, copies, set) = match o.content() {
            ObjectContent::Linked { shared, items, .. } => (
                Some(Arc::as_ptr(shared)),
                items.as_ref().map_or(1, |x| x.len() as u64),
                items.is_some(),
            ),
            _ => (None, 1, false),
        };
        let known = out
            .iter_mut()
            .find(|m| shared.is_some() && m.shared == shared);
        if let Some(m) = known {
            m.copies += copies;
            if m.set && !set {
                m.set = false;
                m.object = o.name.clone();
            }
            continue;
        }
        out.push(Stored {
            object: o.name.clone(),
            triangles: count(o.stored_mesh()),
            copies,
            shared,
            set,
        });
    }
    out
}

/// Triangles drawn, every copy counted.
fn triangles(s: &Session) -> u64 {
    stored(s).iter().map(|m| m.triangles * m.copies).sum()
}

fn is_set(o: &SessionObject) -> bool {
    matches!(o.content(), ObjectContent::Linked { items: Some(_), .. })
}

fn link(o: &SessionObject) -> Option<*const SharedMesh> {
    match o.content() {
        ObjectContent::Linked { shared, .. } => Some(Arc::as_ptr(shared)),
        _ => None,
    }
}

/// [`import`], where an edit of a shared mesh changes all its copies.
fn import_linked(glb: &[u8], name: &str) -> CliResult<Session> {
    let mut s = import(glb, name)?;
    for m in stored(&s).iter().filter(|m| m.shared.is_some()) {
        must(
            &mut s,
            json!({"op": "set_linked_edit", "object": m.object, "on_edit": "all"}),
        )?;
    }
    Ok(s)
}

/// Repairs of a far version for a model with a node tree: its nodes stay
/// where the model has them, so what moves an object moves the mesh under
/// its node instead, and that of everything below it. A shared mesh moves
/// once, if that is right for all its copies; else it stays.
fn keep_nodes(s: &Session, commands: Vec<Value>) -> Vec<Value> {
    if s.objects().iter().all(|o| o.node().is_none()) {
        return commands;
    }
    let mut out = Vec::new();
    let mut moves: Vec<(String, [f64; 3])> = Vec::new();
    let mut turned: Vec<*const SharedMesh> = Vec::new();
    for c in commands {
        let name = c["object"].as_str().unwrap_or_default().to_string();
        if c["op"] != json!("transform") {
            // Turning faces: once for all copies, and a set cannot be edited.
            let o = s
                .object(&name)
                .filter(|_| c["op"] == json!("recalculate_normals"));
            if let Some(l) = o.and_then(link) {
                if o.is_some_and(is_set) || turned.contains(&l) {
                    continue;
                }
                turned.push(l);
            }
            out.push(c);
            continue;
        }
        if c["target"] != json!("object") {
            // Some faces of it: right for one copy only.
            if s.object(&name).is_some_and(|o| link(o).is_none()) {
                out.push(c);
            }
            continue;
        }
        let by = [0, 1, 2].map(|k| c["translate"][k].as_f64().unwrap_or(0.0));
        let mut below = vec![name];
        let mut i = 0;
        while let Some(up) = below.get(i).cloned() {
            for o in s.objects() {
                let parent = o.node().and_then(|n| n.parent.as_deref());
                if parent == Some(&up[..]) && !below.contains(&o.name) {
                    below.push(o.name.clone());
                }
            }
            i += 1;
        }
        for n in below {
            if !moves.iter().any(|m| m.0 == n) {
                moves.push((n, by));
            }
        }
    }
    // The move of object `o` in its own space.
    let own = |o: &SessionObject| {
        let by = moves.iter().find(|m| m.0 == o.name)?.1;
        Some(o.frame().inverse()?.vector(by))
    };
    let mut done: Vec<*const SharedMesh> = Vec::new();
    for (n, by) in &moves {
        let Some(o) = s.object(n).filter(|o| !o.is_node_only()) else {
            continue;
        };
        if let Some(l) = link(o) {
            if done.contains(&l) {
                continue;
            }
            done.push(l);
            let first = own(o);
            let same = |u: &SessionObject| match (first, own(u)) {
                (Some(a), Some(b)) => {
                    (0..3).all(|k| (a[k] - b[k]).abs() <= 1e-6 + 1e-4 * a[k].abs())
                }
                _ => false,
            };
            let mut users = s.objects().iter().filter(|u| link(u) == Some(l));
            if users.any(|u| is_set(u) || !same(u)) {
                continue;
            }
        }
        out.push(json!({"op": "select", "object": n, "select": {"all": true}}));
        out.push(json!({"op": "transform", "object": n, "target": "selection", "translate": by}));
    }
    out
}

/// No far version is asked to go below this: so few triangles cost nothing
/// to draw, and taking more only breaks the shape (a box has 12).
const FAR_FLOOR: u64 = 300;

/// The command for the version for a distance that a ready-made kind builds
/// itself, if it has one and the recipe is nothing but that kind.
fn far_command(r: &Recipe) -> Option<Value> {
    let [c] = &r.commands[..] else {
        return None;
    };
    let has = |k: &AssetKind| c["kind"] == json!(k.name()) && k.fields().contains(&"far");
    let builds = match c["op"].as_str() {
        Some("asset") => AssetKind::ALL.iter().any(has),
        Some("vehicle") => true,
        _ => false,
    };
    if !builds {
        return None;
    }
    let mut c = c.clone();
    c["far"] = json!(true);
    Some(c)
}

/// The model [`far_command`] makes.
fn built_far(r: &Recipe) -> Option<Vec<u8>> {
    let c = far_command(r)?;
    let mut s = Session::new();
    s.share_pictures(&r.pictures);
    if run::apply_reply(&mut s, &c).ok()?["ok"] != json!(true) {
        return None;
    }
    Some(run::export_glb(&mut s).ok()?.0)
}

/// The far version of `glb`: a quarter of its triangles, UVs, materials and
/// skin kept. `built` is one that was built simply: it is taken as it is, or
/// simplified further when it has too many; if that fails, `glb` is
/// simplified. If no attempt gets there whole, the one closest to it.
/// `model`: what `glb` itself has.
fn far_version(
    glb: &[u8],
    built: Option<&[u8]>,
    name: &str,
    budget: &Budget,
    model: &Near,
) -> CliResult<(Vec<u8>, Far)> {
    let near = triangles(&import(glb, name)?);
    let target = (near / 4).max(FAR_FLOOR).min(near);
    let mut best: Option<(Vec<u8>, Far)> = None;
    if let Some(b) = built {
        // An error leaves the other way to make one.
        if let Ok(true) = simplify(b, name, target, budget, model, &mut best) {
            return Ok(best.expect("this attempt"));
        }
    }
    simplify(glb, name, target, budget, model, &mut best)?;
    Ok(best.expect("some attempt"))
}

/// Runs `c`, which cannot fail on a model that was built.
fn must(s: &mut Session, c: Value) -> CliResult<()> {
    let r = run::apply_reply(s, &c)?;
    if r["ok"] == json!(true) {
        return Ok(());
    }
    let m = r["error"]["message"].as_str().unwrap_or("");
    let e = CliError::command("far_version", format!("the far version failed: {m}"));
    Err(match r["error"]["hint"].as_str() {
        Some(h) => e.hint(h),
        None => e,
    })
}

/// Simplifies `glb` to `target` triangles, keeping the best attempt so far
/// in `best`. True: it got there whole.
fn simplify(
    glb: &[u8],
    name: &str,
    target: u64,
    budget: &Budget,
    model: &Near,
    best: &mut Option<(Vec<u8>, Far)>,
) -> CliResult<bool> {
    let total = triangles(&import(glb, name)?);
    // First with every UV seam kept in place, then letting seams move.
    for keep_seams in [true, false] {
        let mut s = import(glb, name)?;
        // What one object cannot give up, the ones after it must: smallest
        // first, each with its share of what is left.
        let mut order = stored(&s);
        order.sort_by_key(|m| m.triangles * m.copies);
        let (mut left, mut tris_left) = (target, total);
        for m in &order {
            let (o, n) = (&m.object, m.triangles * m.copies);
            let goal = (left as f64 * n as f64 / tris_left.max(1) as f64) as u64;
            // What each copy may have.
            let goal = goal / m.copies.max(1);
            tris_left = tris_left.saturating_sub(n);
            if m.shared.is_some() {
                // One mesh for all its copies, as in the model.
                run::apply_reply(
                    &mut s,
                    &json!({"op": "set_linked_edit", "object": o, "on_edit": "all"}),
                )?;
            }
            if goal < m.triangles && !m.set {
                let c = json!({"op": "decimate", "object": o, "triangles": goal.max(1), "preserve_seams": keep_seams});
                let r = run::apply_reply(&mut s, &c)?;
                if r["ok"] != json!(true) {
                    return Err(CliError::command(
                        "far_version",
                        format!(
                            "the far version of '{o}' failed: {}",
                            r["error"]["message"].as_str().unwrap_or("")
                        ),
                    )
                    .hint("nothing was written; build that object more simply, or make it by itself in another recipe"));
                }
            }
            let now = s.object(o).map_or(0, |x| count(x.stored_mesh()));
            left = left.saturating_sub(now * m.copies);
        }
        // Simplifying can turn a sliver round, leave a small part hanging or
        // push a corner into the ground: repaired where that is not seen.
        // Two rounds, as one repair can uncover another.
        for round in 0..3 {
            let bytes = run::export_glb(&mut s)?.0;
            let (broken, repairs) = check::broken_shape(&bytes, name, budget, model)?;
            let repairs = keep_nodes(&s, repairs);
            let far = Far {
                triangles: triangles(&s),
                target,
                bytes: bytes.len() as u64,
                broken,
            };
            let done = far.triangles <= target && far.broken.is_empty();
            let last = done || round == 2 || repairs.is_empty();
            if !last {
                // The repairs name faces of the file.
                s = import_linked(&bytes, name)?;
            }
            let rank = |f: &Far| (f.triangles > target, f.broken.len(), f.triangles);
            if best.as_ref().is_none_or(|b| rank(&far) < rank(&b.1)) {
                *best = Some((bytes, far));
            }
            if done {
                return Ok(true);
            }
            if last {
                break;
            }
            for c in &repairs {
                if run::apply_reply(&mut s, c)?["ok"] != json!(true) {
                    break;
                }
            }
        }
    }
    Ok(false)
}

/// Writes every file, or changes nothing: new files go to temporary names,
/// old ones are moved aside, and a failure moves them back.
fn write_all(dir: &Path, files: &[(PathBuf, Vec<u8>)]) -> CliResult<()> {
    let fail = |p: &Path, e: std::io::Error| {
        CliError::io(format!("cannot write '{}': {e}", p.display()))
            .hint("check that -o names a writable folder with free space; nothing was changed")
    };
    // Folders that are not there yet, the innermost first.
    let fresh: Vec<&Path> = dir
        .ancestors()
        .take_while(|d| !d.as_os_str().is_empty() && !d.exists())
        .collect();
    let mut temps: Vec<PathBuf> = Vec::new();
    // (its place, where the old one went, whether the new one is there)
    let mut placed: Vec<(&Path, Option<PathBuf>, bool)> = Vec::new();
    let mut work = || -> CliResult<()> {
        std::fs::create_dir_all(dir).map_err(|e| fail(dir, e))?;
        for (p, bytes) in files {
            if p.is_dir() {
                // Moving it aside would work, and lose it.
                return Err(fail(p, std::io::Error::other("a folder has this name")));
            }
            let (t, mut f) = beside(p, "tmp").map_err(|e| fail(p, e))?;
            temps.push(t);
            std::io::Write::write_all(&mut f, bytes).map_err(|e| fail(p, e))?;
        }
        for ((p, _), t) in files.iter().zip(&temps) {
            let old = if p.symlink_metadata().is_ok() {
                let (o, _) = beside(p, "old").map_err(|e| fail(p, e))?;
                if let Err(e) = std::fs::rename(p, &o) {
                    let _ = std::fs::remove_file(&o);
                    return Err(fail(p, e));
                }
                Some(o)
            } else {
                None
            };
            placed.push((p, old, false));
            std::fs::rename(t, p).map_err(|e| fail(p, e))?;
            if let Some(l) = placed.last_mut() {
                l.2 = true;
            }
        }
        Ok(())
    };
    let result = work();
    for (p, old, new) in placed.iter().rev() {
        match (old, &result) {
            (Some(o), Ok(())) => drop(std::fs::remove_file(o)),
            (Some(o), Err(_)) => drop(std::fs::rename(o, p)),
            (None, Err(_)) if *new => drop(std::fs::remove_file(p)),
            _ => {}
        }
    }
    if result.is_err() {
        for t in &temps {
            let _ = std::fs::remove_file(t);
        }
        for d in fresh {
            let _ = std::fs::remove_dir(d);
        }
    }
    result
}

/// A new, empty file next to `p`, under a name nothing has.
fn beside(p: &Path, what: &str) -> std::io::Result<(PathBuf, std::fs::File)> {
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("out");
    let mut n = 0;
    loop {
        let t = p.with_file_name(format!(".{name}.{}-{n}.{what}", std::process::id()));
        match std::fs::File::create_new(&t) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 1000 => n += 1,
            r => return r.map(|f| (t, f)),
        }
    }
}

/// Everything `make` makes but the picture.
struct Made {
    session: Session,
    glb: Vec<u8>,
    far_glb: Vec<u8>,
    /// The check result.
    reply: Value,
    repairs: Repairs,
}

fn visible(s: &Session) -> Vec<String> {
    let shown = s
        .objects()
        .iter()
        .filter(|o| !o.hidden && !o.is_node_only() && o.curve().is_none());
    shown.map(|o| o.name.clone()).collect()
}

/// Name of the checkpoint a session goes back to after [`animal_far`].
const START: &str = "make: the model";

/// The far version an animal brings along, as a file with the nodes of the
/// animal's own; none if the recipe does more than make, move and trim that
/// one animal: another command would have changed only the near mesh.
fn animal_far(r: &Recipe, session: &mut Session) -> CliResult<Option<Vec<u8>>> {
    let all: Vec<&str> = session
        .objects()
        .iter()
        .filter(|o| !o.hidden)
        .map(|o| o.name.as_str())
        .collect();
    let [one] = all[..] else {
        return Ok(None);
    };
    let one = one.to_string();
    // These act on both versions, when they act on the animal.
    let own = |c: &Value| c["object"] == json!(one);
    let both = |c: &Value| match c["op"].as_str() {
        Some("delete_action") => true,
        Some("set_transform" | "place" | "align" | "snap_to_surface") => own(c),
        Some("transform") => {
            own(c) && c["target"] == "object" && c["faces"].is_null() && c["vertices"].is_null()
        }
        _ => false,
    };
    let more = r.commands.get(1..).unwrap_or_default();
    if r.commands.first().is_none_or(|c| c["op"] != "animal") || !more.iter().all(both) {
        return Ok(None);
    }
    let Some(report) = session.creature_report(&one, &[one.as_str()]) else {
        return Ok(None);
    };
    let Some(far) = report["far_object"].as_str().map(str::to_string) else {
        return Ok(None);
    };
    if session.object(&far).is_none() {
        return Ok(None);
    }
    // Game code finds the same names in both files, so the far version goes
    // out under the animal's.
    must(session, json!({"op": "checkpoint", "name": START}))?;
    let mut named = |from: &str, to: &str| {
        must(
            session,
            json!({"op": "rename_object", "object": from, "name": to}),
        )
    };
    named(&one, "make: the near version")?;
    named(&far, &one)?;
    let bytes = run::export_object(session, &one)?;
    must(session, json!({"op": "restore", "name": START}))?;
    must(session, json!({"op": "drop_checkpoint", "name": START}))?;
    Ok(Some(bytes))
}

/// The clips of a GLB that move the skeleton with all of `joints`, by name,
/// in the file's order.
fn clips_in(glb: &[u8], joints: &[&Value]) -> Vec<Value> {
    let json = || {
        let n = u32::from_le_bytes(glb.get(12..16)?.try_into().ok()?) as usize;
        serde_json::from_slice::<Value>(glb.get(20..)?.get(..n)?).ok()
    };
    let g = json().unwrap_or_default();
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let name = |i: &Value| Some(&g["nodes"][i.as_u64()? as usize]["name"]);
    let mut own: Vec<Value> = Vec::new();
    for skin in list(&g["skins"]) {
        let nodes = list(&skin["joints"]);
        let has = |j: &&Value| nodes.iter().any(|n| name(n) == Some(*j));
        if joints.iter().all(has) {
            own.extend(nodes);
        }
    }
    let moves = |a: &Value| {
        let c = list(&a["channels"]);
        c.iter().any(|c| own.contains(&c["target"]["node"]))
    };
    let clips = list(&g["animations"]);
    let clips = clips.iter().filter(|a| moves(a));
    clips.map(|a| a["name"].clone()).collect()
}

/// What `creature.json` says about the one animal in the model; null, with
/// a warning, when there are several. The sizes are those of the exported
/// file: `glb`, and `reply`, its check.
fn creature(
    r: &Recipe,
    session: &Session,
    glb: &[u8],
    reply: &Value,
    far: &Far,
    warnings: &mut Vec<Value>,
) -> CliResult<Value> {
    let shown = visible(session);
    let shown: Vec<&str> = shown.iter().map(String::as_str).collect();
    let reports = shown
        .iter()
        .filter_map(|n| session.creature_report(n, &shown));
    let mut reports: Vec<Value> = reports.collect();
    if reports.len() > 1 {
        warnings.push(json!(format!(
            "the model holds {} animals, and creature.json describes one: it was not written; make each animal on its own",
            reports.len()
        )));
        return Ok(Value::Null);
    }
    let Some(mut c) = reports.pop() else {
        return Ok(Value::Null);
    };
    let joints: Vec<&Value> = c["roles"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|x| x.1)
        .collect();
    let clips = clips_in(glb, &joints);
    if !clips.contains(&c["walk_clip"]) {
        c["walk_speed_mps"] = Value::Null;
    }
    if let Some(c) = c.as_object_mut() {
        c.remove("far_object");
        c.remove("walk_clip");
    }
    c["clips"] = json!(clips);
    c["file"] = json!(format!("{}.glb", r.name));
    c["bytes"] = reply["bytes"].clone();
    c["triangles"] = reply["triangles"].clone();
    c["materials"] = check_of(reply, "material_count")["value"].clone();
    c["texture_px"] = check_of(reply, "texture_size")["value"].clone();
    c["far"] = json!({
        "file": format!("{}_far.glb", r.name), "triangles": far.triangles, "bytes": far.bytes,
    });
    Ok(c)
}

/// The far version `bytes` that the model's own op made, untouched, if it
/// is small enough and keeps its shape.
fn as_built(
    bytes: Vec<u8>,
    glb: &[u8],
    name: &str,
    budget: &Budget,
    model: &Near,
) -> CliResult<Option<(Vec<u8>, Far)>> {
    let near = triangles(&import(glb, name)?);
    let far = Far {
        triangles: triangles(&import(&bytes, name)?),
        // Built before the model's last triangle was counted: a quarter of
        // 9,599 may be 2,400.
        target: near.div_ceil(4).max(FAR_FLOOR).min(near),
        bytes: bytes.len() as u64,
        broken: check::broken_shape(&bytes, name, budget, model)?.0,
    };
    let whole = far.triangles <= far.target && far.broken.is_empty();
    Ok(whole.then_some((bytes, far)))
}

/// Why there is nothing to write, for a recipe.
fn nothing_made(e: CliError, s: &Session) -> CliError {
    if e.code != "export" {
        return e;
    }
    let hidden = s.objects().iter().any(|o| o.hidden);
    if let Some(c) = s.objects().iter().find(|o| o.curve().is_some()).filter(|_| !hidden) {
        let name = Value::from(c.name.as_str());
        return CliError::command("export", "the recipe makes only curves, which have no faces").hint(format!(
            "add {{\"op\":\"curve_to_mesh\",\"object\":{name},\"bevel_depth\":0.05}}, which makes a tube along it"
        ));
    }
    let what = if hidden {
        "every object the recipe makes is hidden"
    } else {
        "the recipe makes no object"
    };
    CliError::command("export", what).hint(if hidden {
        "leave out set_visibility, or show one with {\"op\":\"set_visibility\",\"object\":\"NAME\",\"hidden\":false}"
    } else {
        "add a command that does, such as {\"op\":\"create_primitive\",\"kind\":\"cube\",\"name\":\"box\"}"
    })
}

/// An error of `make`, without advice that a recipe's writer cannot follow.
fn for_the_writer(mut e: CliError, agent: bool) -> CliError {
    e.message = in_recipe(&e.message);
    let hint = in_recipe(e.hint.as_deref().unwrap_or(""));
    let hint = match (e.code.as_str(), &hint[..]) {
        // The parser speaks of commands.
        ("parse", h) if h.starts_with("commands must be one JSON object") => {
            RECIPE_HINT.to_string()
        }
        ("io", _) if e.message.contains("UTF-8") => {
            "send the recipe as JSON text in UTF-8".into()
        }
        ("io", _) if e.message.contains("memory") => {
            "nothing was written; send a shorter recipe".into()
        }
        ("io", _) if agent => {
            "the recipe is not the cause: whoever runs meshforge must make its folder readable and writable".into()
        }
        (_, "") => "nothing was written; build the model with fewer or simpler parts".into(),
        _ => hint,
    };
    e.hint = Some(if agent && hint == RECIPE_HINT {
        agent_hint()
    } else {
        hint
    });
    e
}

/// The same for the warnings of a model that was made.
fn warnings_for_the_writer(mut warnings: Vec<Value>) -> Vec<Value> {
    for w in &mut warnings {
        if let Some(t) = w.as_str() {
            *w = json!(in_recipe(t));
        }
    }
    warnings
}

/// Builds and checks a recipe. `r` keeps the commands as they ran.
fn assemble(r: &mut Recipe) -> CliResult<Made> {
    let mut warnings = Vec::new();
    let mut session = build(r, &mut warnings)?;
    refuse_copies(&session)?;
    let glb = run::export_glb(&mut session);
    let glb = glb.map_err(|e| nothing_made(e, &session))?.0;
    refuse_outside_images(&glb)?;
    refuse_images(&glb)?;
    // A single object keeps its own name in the fixes.
    let object = match &visible(&session)[..] {
        [one] => one.clone(),
        _ => r.name.clone(),
    };
    let Examined {
        mut reply,
        repairs,
        cavities,
        ..
    } = check::examine(&glb, glb.len() as u64, &object, &r.budget, Some(&session))?;
    let model = Near {
        fails: failed(&reply),
        cavities,
    };
    // An animal brings its own, taken as it is when it is whole.
    let own = match animal_far(r, &mut session)? {
        Some(bytes) => as_built(bytes, &glb, &object, &r.budget, &model)?,
        None => None,
    };
    let (far_glb, far) = match own {
        Some(own) => own,
        None => {
            let built = built_far(r);
            far_version(&glb, built.as_deref(), &object, &r.budget, &model)?
        }
    };
    check::add_far(&mut reply, &far);
    let creature = creature(r, &session, &glb, &reply, &far, &mut warnings)?;
    reply["creature"] = creature;
    reply["name"] = json!(r.name);
    if let Some(w) = reply["warnings"].as_array_mut() {
        warnings.append(w);
        *w = warnings_for_the_writer(warnings);
    }
    Ok(Made {
        session,
        glb,
        far_glb,
        reply,
        repairs,
    })
}

type Build = fn(&mut Recipe) -> CliResult<Made>;

/// Time for trying fixes: none is started that would likely end after
/// `until`, going by the longest so far.
struct Tries {
    until: Instant,
    longest: std::cell::Cell<Duration>,
    build: Build,
}

impl Tries {
    /// `one` is how long a build takes.
    fn new(one: Duration, limit: Duration, build: Build) -> Tries {
        Tries {
            until: Instant::now() + limit,
            longest: std::cell::Cell::new(one),
            build,
        }
    }

    /// The check result of `r` with other commands. A panic is a fix that
    /// does not work.
    fn check(&self, r: &Recipe, commands: &[Value]) -> Option<Value> {
        let start = Instant::now();
        if start + self.longest.get() > self.until {
            return None;
        }
        let mut t = r.clone();
        t.commands = commands.to_vec();
        t.sent = Vec::new();
        t.seed = None;
        // `make` keeps the panic's text to itself (see `no_panic`).
        let build = std::panic::AssertUnwindSafe(|| (self.build)(&mut t).ok());
        let m = std::panic::catch_unwind(build).ok().flatten();
        self.longest.set(self.longest.get().max(start.elapsed()));
        Some(m?.reply)
    }
}

/// Completes the fixes with what was tried and found to work.
fn fixes(r: &Recipe, m: &mut Made, tries: &Tries) {
    if r.kind {
        return kind_fixes(r, m, tries);
    }
    let after = |fix: &[Value]| tries.check(r, &[&r.commands[..], fix].concat());
    check::offer(&mut m.reply, &m.repairs, &after);
}

/// Said before the version for a distance is offered: it shows less.
const SIMPLER: &str = "for the simpler version, meant for a distance, ";

/// A kind takes fields, not commands, so its fixes say which field to
/// change, or give the recipe with commands that repairs it. Every one was
/// tried: the check it belongs to passes with it, and no other gets worse.
fn kind_fixes(r: &Recipe, m: &mut Made, tries: &Tries) {
    let before: Vec<String> = failed(&m.reply);
    let was = m.reply.clone();
    // Whether `c` makes the checks in `goal` pass.
    let passes = |c: &[Value], goal: &[String]| {
        tries
            .check(r, c)
            .is_some_and(|a| check::better(&was, &a, goal))
    };
    // One change for all of them if there is one, else one each.
    let all = field_fix(&r.commands[0], &before, &|c| passes(c, &before));
    for id in &before {
        let goal = std::slice::from_ref(id);
        let fix = all
            .clone()
            .or_else(|| {
                // With one goal, `all` was this.
                let more = before.len() > 1;
                more.then(|| field_fix(&r.commands[0], goal, &|c| passes(c, goal)))?
            })
            .or_else(|| animal_fix(r, m, id, tries))
            .or_else(|| {
                let mut ways: Vec<(&str, Vec<Value>)> = Vec::new();
                for (_, more) in m.repairs.iter().filter(|x| x.0 == *id) {
                    ways.push(("", [&r.commands[..], more].concat()));
                }
                // Where that does not get there, the version for a distance,
                // as it is and simplified.
                let far = far_command(r).filter(|c| c["op"] == "asset" && *c != r.commands[0]);
                if let Some(far) = far.filter(|_| COSTS.contains(&&id[..])) {
                    ways.push((SIMPLER, vec![far.clone()]));
                    let shown = visible(&m.session).pop().filter(|_| id == "triangles");
                    if let Some(o) = shown {
                        let n = (r.budget.triangles * 19 / 20).max(4);
                        let fewer = json!({"op": "decimate", "object": o, "triangles": n});
                        ways.push((SIMPLER, vec![far, fewer]));
                    }
                }
                let (what, commands) = ways.into_iter().find(|(_, c)| passes(c, goal))?;
                let recipe = json!({"name": r.name, "budget": r.budget_arg, "commands": commands});
                Some(format!("no field of this kind changes this; {what}send the model as commands: {recipe}"))
            })
            .unwrap_or_else(|| {
                let words = words_of(&m.reply, id);
                let more = match r.agent {
                    false => "raise \"budget\", or ".to_string(),
                    true => larger_budget(r, &m.reply, id)
                        .map_or(String::new(), |b| format!("set \"budget\" to \"{b}\", or ")),
                };
                format!("{words}. No single field of this kind was found to change this: {more}build the model with \"commands\" instead of \"kind\"")
            });
        for c in m.reply["checks"].as_array_mut().into_iter().flatten() {
            if c["id"] == json!(id) {
                c["fix"] = json!(fix);
            }
        }
    }
}

/// The named budget that `id` would pass with, if there is one.
fn larger_budget(r: &Recipe, reply: &Value, id: &str) -> Option<&'static str> {
    let value = check_of(reply, id)["value"].as_u64()?;
    let limit = |b: &Budget| match id {
        "triangles" => Some(b.triangles),
        "file_size" => Some(b.bytes),
        _ => None,
    };
    let fits = |n: &str| Budget::named(n).and_then(|b| limit(&b)) >= Some(value);
    let names = check::BUDGET_NAMES.into_iter();
    names.filter(|n| *n != r.budget.name).find(|n| fits(n))
}

/// What to do about an animal over its budget. Its mesh and coat have one
/// size whatever the fields say, so: more budget, or, for triangles, the
/// animal simplified by a command, if it comes out whole.
fn animal_fix(r: &Recipe, m: &Made, id: &str, tries: &Tries) -> Option<String> {
    if r.commands[0]["op"] != "animal" {
        return None;
    }
    let (key, what) = match id {
        "triangles" => ("triangles", "triangles"),
        "file_size" => ("bytes", "bytes"),
        "texture_size" => ("texture", "pixels on the coat's side"),
        "material_count" => ("materials", "material(s)"),
        _ => return None,
    };
    let c = check_of(&m.reply, id);
    let (value, limit) = (c["value"].as_u64()?, c["limit"].as_u64()?);
    let mut words = format!(
        "this animal has {value} {what}, and no field changes that enough: leave \"budget\" out"
    );
    if !r.agent {
        words += &format!(", or raise its \"{key}\" to {value} or more");
    }
    // Simpler than its far version it is no longer much of an animal.
    let goal = limit * 95 / 100;
    let shown = visible(&m.session);
    let ("triangles", [one], true) = (id, &shown[..], goal * 4 >= value) else {
        return Some(words);
    };
    let simpler = json!({"op": "decimate", "object": one, "triangles": goal, "keep_shells": true});
    let commands = [&r.commands[..], &[simpler]].concat();
    let whole = tries.check(r, &commands).is_some_and(|a| {
        let same = |k: &str| a["creature"][k] == m.reply["creature"][k];
        check::better(&m.reply, &a, &[id.to_string()])
            && ["roles", "clips", "walk_speed_mps"].into_iter().all(same)
    });
    if !whole {
        return Some(words);
    }
    let budget = if r.budget_arg.is_string() {
        r.budget_arg.clone()
    } else {
        // In full: without a kind, what is left out is a prop's.
        let b = &r.budget;
        let mut all = json!({"triangles": b.triangles, "bytes": b.bytes, "texture": b.texture});
        if let Some(n) = b.materials {
            all["materials"] = json!(n);
        }
        all
    };
    let recipe = json!({"name": r.name, "budget": budget, "commands": commands});
    Some(format!("{words}; or, for a simpler animal within this budget with the same skeleton and clips, send the model as commands: {recipe}"))
}

/// The entry of the check `id` in a result; null if it has none.
fn check_of<'a>(reply: &'a Value, id: &str) -> &'a Value {
    static NONE: Value = Value::Null;
    let mut c = reply["checks"].as_array().into_iter().flatten();
    c.find(|c| c["id"] == json!(id)).unwrap_or(&NONE)
}

fn words_of(reply: &Value, id: &str) -> String {
    let fix = check_of(reply, id)["fix"].as_str();
    fix.unwrap_or_default().to_string()
}

/// The checks of what a model costs: less of it is what helps.
const COSTS: &[&str] = &["triangles", "file_size", "texture_size", "material_count"];

/// Whether another value of field `f` could make the command `c` pass the
/// checks in `goal`. What cannot is not tried: every try builds the model.
fn can_help(c: &Value, f: &schema::Field, goal: &[String]) -> bool {
    // Another kind, species or style is another model, not a repair.
    if ["seed", "kind", "species", "style", "far"].contains(&f.name) {
        return false;
    }
    if c["op"] == "animal" {
        // Its mesh and coat have one size whatever the fields say; a
        // plainer coat can be a smaller image. (Other ears save 2 % of the
        // file: too little to change how it looks.)
        return goal == ["file_size"] && f.name == "pattern";
    }
    // An asset takes the fields of its kind, and "textures".
    let kind = AssetKind::ALL.iter().find(|k| c["kind"] == json!(k.name()));
    if let Some(k) = kind.filter(|_| c["op"] == "asset") {
        if f.name == "textures" {
            // Only a tree has another shape without images. A far version
            // may be: without UVs, more of it can be simplified away.
            if *k != AssetKind::Tree && goal == ["triangles"] {
                return false;
            }
        } else if !k.fields().contains(&f.name) {
            return false;
        }
    }
    // A switch adds a part: turning one on costs more.
    let cost = goal.iter().any(|g| COSTS.contains(&&g[..]));
    let on = c[f.name].as_bool().unwrap_or(f.default == Some("true"));
    f.ty != "bool" || !cost || on
}

/// The change to one field of the command `c` that makes `passes` true and
/// takes the least away. `goal`: the checks to repair.
fn field_fix(c: &Value, goal: &[String], passes: &dyn Fn(&[Value]) -> bool) -> Option<String> {
    let spec = schema::op_spec(c["op"].as_str()?)?;
    let with = |k: &str, v: Value| {
        let mut c = c.clone();
        c[k] = v;
        passes(&[c])
    };
    let now = |f: &schema::Field| match c.get(f.name) {
        Some(v) => Some(v.clone()),
        None => serde_json::from_str(f.default?).ok(),
    };
    let place = goal
        .iter()
        .all(|g| ["ground", "floating"].contains(&&g[..]));
    let center = c["center"].as_array().filter(|p| place && p.len() == 3);
    if let Some(p) = center {
        let on_ground = json!([p[0], 0, p[2]]);
        if p[1] != json!(0) && with("center", on_ground.clone()) {
            return Some(format!("set \"center\" to {on_ground}"));
        }
    }
    let own = || spec.fields.iter().filter(|f| can_help(c, f, goal));
    // Counts: the highest that passes, of the field that loses the least.
    let mut best: Option<(f64, String)> = None;
    for f in own().filter(|f| f.ty == "int") {
        let (Some(from), Some(least)) = (
            now(f).and_then(|v| v.as_u64()),
            f.range.and_then(|r| r.min).map(|m| m as u64),
        ) else {
            continue;
        };
        if from <= least || !with(f.name, json!(least)) {
            continue;
        }
        let (mut ok, mut bad) = (least, from);
        while bad - ok > 1 {
            let mid = ok + (bad - ok) / 2;
            if with(f.name, json!(mid)) {
                ok = mid;
            } else {
                bad = mid;
            }
        }
        let kept = ok as f64 / from as f64;
        if best.as_ref().is_none_or(|b| kept > b.0) {
            let or = if ok > least { " or fewer" } else { "" };
            best = Some((kept, format!("lower \"{}\" to {ok}{or}", f.name)));
        }
    }
    if let Some((_, fix)) = best {
        return Some(fix);
    }
    for f in own() {
        let other: Vec<Value> = if f.ty == "bool" {
            let on = now(f).is_some_and(|v| v == json!(true));
            vec![json!(!on)]
        } else {
            let from = now(f);
            let all = f.enum_values.iter().map(|v| json!(v));
            all.filter(|v| Some(v) != from.as_ref()).collect()
        };
        if let Some(v) = other.into_iter().find(|v| with(f.name, v.clone())) {
            return Some(format!("set \"{}\" to {v}", f.name));
        }
    }
    None
}

/// Set by main: errors are printed as JSON too.
pub static JSON: AtomicBool = AtomicBool::new(true);

/// Runs `f`; a panic in it (a bug, or no threads to be had) is an error like
/// any other.
fn no_panic<T>(f: impl FnOnce() -> CliResult<T>) -> CliResult<T> {
    wall::no_panic(f, |t| {
        if wall::no_thread(&t) {
            return no_threads(&"the system has no room for them");
        }
        CliError::command("internal", format!("meshforge has a bug: {t}"))
            .hint("nothing was written; build the model another way, or leave out the last thing you added")
    })
}

/// What one `make` may take.
struct Limits {
    time: Duration,
    rss_kib: u64,
}

/// Building: past a limit the process ends with exit 1, nothing written.
const WORKING: u8 = 0;
/// Writing files: this is let finish.
const WRITING: u8 = 1;
/// Trying fixes: past a limit the process ends with the result as written.
const TRYING: u8 = 2;
const DONE: u8 = 3;
const STOPPED: u8 = 4;

/// What the work has taken too much of, if anything.
#[derive(Clone, Copy)]
enum Past {
    Time,
    Memory,
}

fn past(time: Duration, rss_kib: u64, l: &Limits) -> Option<Past> {
    if time >= l.time {
        Some(Past::Time)
    } else if rss_kib > l.rss_kib {
        Some(Past::Memory)
    } else {
        None
    }
}

/// The same in words.
#[cfg(test)]
fn over(time: Duration, rss_kib: u64, l: &Limits) -> Option<String> {
    Some(in_words(past(time, rss_kib, l)?, l))
}

fn in_words(p: Past, l: &Limits) -> String {
    if matches!(p, Past::Time) {
        let s = l.time.as_secs();
        format!("the recipe takes more than {s} seconds")
    } else {
        let much = match l.rss_kib >> 20 {
            0 => format!("{} MB", (l.rss_kib * 1024 + 500_000) / 1_000_000),
            gb => format!("{gb} GB"),
        };
        format!("the recipe takes more than {much} of memory")
    }
}

/// What helps against what [`over`] says.
fn stop_hint(what: &str) -> &'static str {
    if what.contains("memory") {
        "nothing was written; make fewer or simpler parts and fewer or smaller images (1024 pixels a side is plenty), or split the model into two recipes"
    } else {
        "nothing was written; use fewer faces, fewer or smaller images and bakes, and fewer steps, or split the model into two recipes"
    }
}

/// The model as written, for when trying fixes must be given up.
struct Written {
    until: Instant,
    answer: Answer,
}

struct Watched {
    state: AtomicU8,
    written: Mutex<Option<Written>>,
}

/// Ends the process when the work takes too long or too much memory, which
/// nothing inside it could be made to do. What it says then is prepared
/// here: at the end there may be no memory to put it together.
struct Watch {
    shared: Arc<Watched>,
    /// `--agent`: a failed allocation ends the process the same way.
    wall: bool,
}

fn stopped(what: String) -> Answer {
    let hint = stop_hint(&what);
    Answer::error(&too_much(what, hint), JSON.load(Ordering::SeqCst))
}

/// From here on the process has an answer when it would otherwise abort: for
/// want of memory, or for another reason, such as a stack that is full.
fn arm() {
    wall::small_steps();
    let aborted = CliError::command(
        "internal",
        "the work was aborted (a full stack, no memory for a thread, or a bug in meshforge)",
    )
    .hint("nothing was written; make fewer or simpler parts, or build the model another way");
    wall::answer(Some(Box::new([
        stopped("the recipe takes more memory than this process may use".into()),
        Answer::error(&aborted, JSON.load(Ordering::SeqCst)),
    ])));
}

impl Watch {
    fn start(limits: Limits, wall: bool) -> CliResult<Watch> {
        let no_time = stopped(in_words(Past::Time, &limits));
        let no_memory = stopped(in_words(Past::Memory, &limits));
        let memory = wall::Memory::open();
        let shared = Arc::new(Watched {
            state: AtomicU8::new(WORKING),
            written: Mutex::new(None),
        });
        let w = shared.clone();
        let from = Instant::now();
        // No allocation from here on: that may be what ends the work.
        let watch = move || loop {
            // Memory can grow by 100 MB in a few hundredths of a second.
            std::thread::sleep(Duration::from_millis(5));
            let state = w.state.load(Ordering::SeqCst);
            match state {
                WRITING => continue,
                WORKING | TRYING => {}
                _ => return,
            }
            let rss = memory.resident_kib().unwrap_or(0);
            let what = past(from.elapsed(), rss, &limits);
            let written = w.written.lock().ok().and_then(|mut x| {
                let late = x.as_ref().is_some_and(|x| Instant::now() >= x.until);
                (state == TRYING && (late || what.is_some())).then(|| x.take())?
            });
            if written.is_none() && (state == TRYING || what.is_none()) {
                continue;
            }
            let stop = w
                .state
                .compare_exchange(state, STOPPED, Ordering::SeqCst, Ordering::SeqCst);
            if stop.is_err() {
                continue;
            }
            match (written, what) {
                (Some(x), _) => x.answer.give(),
                (None, Some(Past::Memory)) => no_memory.give(),
                (None, _) => no_time.give(),
            }
        };
        let thread = std::thread::Builder::new().spawn(watch);
        thread.map_err(|e| no_threads(&e))?;
        Ok(Watch { shared, wall })
    }
    #[allow(deprecated)] // newer Rust renames fetch_update to try_update; our minimum, 1.85, lacks that
    fn enter(&self, state: u8) {
        let set = |old: u8| (old != STOPPED).then_some(state);
        let s = &self.shared.state;
        if s.fetch_update(Ordering::SeqCst, Ordering::SeqCst, set)
            .is_err()
        {
            // The process is ending.
            loop {
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }

    /// From here on the work is let finish, and has some memory of its own
    /// for that.
    fn writing(&self) {
        self.enter(WRITING);
        if self.wall && !wall::spare(true) {
            // Nothing is touched yet: what the last answer says is so.
            wall::give_up();
        }
    }

    /// The first files are to be written: until they are, there is nothing
    /// to say.
    fn first_writing(&self) {
        self.writing();
        if self.wall {
            wall::answer(None);
        }
    }

    /// The files are there: `out` is the result, whatever fails now.
    fn written(&self, out: &Out, code: u8) -> Answer {
        let json = JSON.load(Ordering::SeqCst);
        let a = Answer::result(out, code, json);
        if self.wall {
            wall::answer(Some(Box::new([a.clone(), a.clone()])));
            wall::spare(false);
        }
        a
    }

    /// From here on `out` is the result if `limit` passes.
    fn trying(&self, out: &Out, code: u8, limit: Duration) {
        let answer = self.written(out, code);
        if let Ok(mut w) = self.shared.written.lock() {
            *w = Some(Written {
                until: Instant::now() + limit,
                answer,
            });
        }
        self.enter(TRYING);
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.enter(DONE);
    }
}

fn no_threads(e: &dyn std::fmt::Display) -> CliError {
    let what = format!("the threads of make cannot be started ({e})");
    too_much(what, "nothing was written; whoever runs meshforge must allow it threads and more memory, or set RAYON_NUM_THREADS lower")
}

/// Starts the threads that share the work, which otherwise the first
/// command would, and panic where there is no room for them.
#[cfg(feature = "parallel")]
fn start_threads() -> CliResult<()> {
    use std::error::Error;
    match rayon::ThreadPoolBuilder::new().build_global() {
        // Without a source: they run already.
        Err(e) if e.source().is_some() => Err(no_threads(&e)),
        _ => Ok(()),
    }
}
#[cfg(not(feature = "parallel"))]
fn start_threads() -> CliResult<()> {
    Ok(())
}

/// `meshforge make RECIPE -o DIR [--agent]`.
pub fn make(recipe: &str, dir: &str, seconds: u64, agent: bool) -> CliResult<(Out, u8)> {
    make_limited(recipe, dir, seconds, agent).map_err(|e| for_the_writer(e, agent))
}

fn make_limited(recipe: &str, dir: &str, seconds: u64, agent: bool) -> CliResult<(Out, u8)> {
    if agent {
        arm();
    }
    let (text, origin) = run::read_commands(recipe).map_err(|e| {
        e.hint("pass the recipe as a .json file, as JSON text, or on stdin with '-'")
    })?;
    let trials = Duration::from_secs(TRIAL_SECONDS);
    let watch = Watch::start(
        Limits {
            time: Duration::from_secs(seconds),
            rss_kib: if agent { AGENT_RSS_KIB } else { MAX_RSS_KIB },
        },
        agent,
    )?;
    let work = || {
        no_panic(|| {
            let recipe = run::parse_json(&text, &origin)?;
            make_in(parse_for(recipe, agent)?, dir, trials, &watch, assemble)
        })
    };
    if !agent {
        return work();
    }
    start_threads()?;
    wall::on_fixed_stack(work).unwrap_or_else(|e| Err(no_threads(&e)))
}

/// The warning for a `creature.json` in `dir` that an earlier animal called
/// `name` left: this model takes the place of its .glb. It is not ours to
/// delete. One that names another .glb still holds.
fn stale_creature(dir: &Path, name: &str) -> Option<String> {
    let p = dir.join("creature.json");
    let size = std::fs::symlink_metadata(&p).ok()?.len();
    // Ours are a few kilobytes.
    let small = p.is_file() && size < 1 << 20;
    let old = small.then(|| std::fs::read(&p).ok()).flatten();
    let old: Option<Value> = old.and_then(|b| serde_json::from_slice(&b).ok());
    let about = old.as_ref().and_then(|v| v["file"].as_str());
    if about.is_some_and(|f| f != format!("{name}.glb")) {
        return None;
    }
    Some(format!(
        "'{}' was there before and was left alone, but it does not describe this model: delete it, or write to another folder",
        p.display()
    ))
}

/// `build` makes the models that fixes are tried on.
fn make_in(
    mut r: Recipe,
    dir: &str,
    trials: Duration,
    watch: &Watch,
    build: Build,
) -> CliResult<(Out, u8)> {
    let start = Instant::now();
    let mut m = assemble(&mut r)?;
    let one = start.elapsed();

    let mut opts = render::RenderOptions::default_preview();
    opts.style = render::Style::Beauty;
    opts.depth_cue = false;
    let png = render::render_session(&m.session, &visible(&m.session), &opts)?;
    let dir = Path::new(dir);
    let path = |tail: &str| dir.join(format!("{}{tail}", r.name));
    let show = |p: PathBuf| p.to_string_lossy().into_owned();
    if let Some(w) = m.reply["warnings"].as_array_mut() {
        w.extend(png.warnings.iter().map(|w| json!(w)));
    }
    m.reply["files"] = json!({
        "glb": show(path(".glb")), "far_glb": show(path("_far.glb")),
        "png": show(path(".png")), "json": show(path(".json")),
        "creature": null,
    });
    // Of a fixed name, as game code looks for it beside the model.
    let creature = m.reply["creature"].is_object().then(|| {
        let p = dir.join("creature.json");
        m.reply["files"]["creature"] = json!(show(p.clone()));
        (p, format!("{:#}\n", m.reply["creature"]).into_bytes())
    });
    if creature.is_none() {
        if let Some(old) = stale_creature(dir, &r.name) {
            if let Some(w) = m.reply["warnings"].as_array_mut() {
                w.push(json!(old));
            }
        }
    }
    let json_file = |j: &Value| (path(".json"), format!("{j}\n").into_bytes());
    let mut j = m.reply.clone();
    let ok = failed(&j).is_empty();
    if !ok {
        if let Some(w) = j["warnings"].as_array_mut() {
            w.push(json!(
                "the fixes are words only: trying them failed or took too long"
            ));
        }
    }
    watch.first_writing();
    let mut files = vec![
        (path(".glb"), std::mem::take(&mut m.glb)),
        (path("_far.glb"), std::mem::take(&mut m.far_glb)),
        (path(".png"), png.bytes),
        json_file(&j),
    ];
    files.extend(creature);
    write_all(dir, &files)?;
    if ok {
        let (out, code) = check::finish(j);
        watch.written(&out, code);
        return Ok((out, code));
    }
    // The model is safe now: whatever a trial does, this is the result.
    let (words, code) = check::finish(j);
    watch.trying(&words, code, trials);
    let tried = no_panic(|| {
        fixes(&r, &mut m, &Tries::new(one, trials, build));
        Ok(m.reply)
    });
    watch.writing();
    match tried {
        Ok(j) if write_all(dir, &[json_file(&j)]).is_ok() => Ok(check::finish(j)),
        _ => Ok((words, code)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::material::decode_image;
    use crate::render::{render_session, RenderOptions, Style, View};

    #[test]
    fn names_are_safe_file_names() {
        for (from, to) in [
            ("Old oak barrel!", "Old_oak_barrel"),
            ("../../etc/passwd", "etc_passwd"),
            ("été", "t"),
            ("_far_", "_far"),
        ] {
            match file_name(from) {
                Ok(n) => assert_eq!(n, to),
                Err(e) => assert!(to == "_far" && e.message.contains("_far"), "{}", e.message),
            }
        }
        for n in ["  ", "木", "?!", "barrel_far", "Barrel_FAR"] {
            let e = file_name(n).unwrap_err();
            assert_eq!(
                (e.exit.code(), &e.fields["field"]),
                (1, &json!("name")),
                "{n}"
            );
        }
    }

    #[test]
    fn recipes_are_checked() {
        for (r, says) in [
            (json!(3), "must be a JSON object"),
            (json!({}), "no \"kind\""),
            (json!({"kind":"barrel","commands":[]}), "not both"),
            (json!({"commands":[],"size":[1,1,1]}), "no field \"size\""),
            (json!({"kind":"barrel","budget":"big"}), "budget 'big'"),
            (json!({"kind":"barrel","budget":{"tris":5}}), "no 'tris'"),
            (json!({"kind":"tree","seed":-1}), "seed"),
            (json!({"kind":"barrel","far":true}), "leave out \"far\""),
            (json!({"kind":"vehicle","far":true}), "leave out \"far\""),
        ] {
            let e = parse(r.clone())
                .err()
                .unwrap_or_else(|| panic!("{r} parsed"));
            assert!(e.message.contains(says), "{r}: {}", e.message);
        }
        let e = parse(json!({})).err().unwrap();
        let hint = e.hint.unwrap_or_default();
        assert!(hint.contains("\"kind\":\"vehicle\""), "{hint}");
        for r in [
            json!({"kind":"barrel","commands":null}),
            json!({"kind":"barrel","far":null}),
            json!({"kind":null,"commands":[]}),
        ] {
            assert!(parse(r.clone()).is_ok(), "{r}");
        }
        let r = parse(json!({"kind":"barrel","hoops":2,"budget":{"triangles":800}})).unwrap();
        assert_eq!((r.budget.triangles, r.budget.bytes), (800, 1_000_000));
        let c = json!({"op":"asset","kind":"barrel","name":"barrel","hoops":2});
        assert_eq!(r.commands, [c]);
        // The name of a vehicle is the files' alone.
        let r = parse(json!({"kind":"vehicle","name":"Red taxi","color":"red"})).unwrap();
        assert_eq!((&r.name[..], r.budget.triangles), ("Red_taxi", 10_000));
        assert_eq!(r.commands, [json!({"op":"vehicle","color":"red"})]);
        // By its other name.
        let r = parse(json!({"kind":"car","color":"red"})).unwrap();
        assert_eq!((&r.name[..], r.budget.triangles), ("car", 10_000));
        assert_eq!(
            r.commands,
            [json!({"op":"vehicle","style":"car","color":"red"})]
        );
        // "car" is any of them that says so.
        for kind in ["car", "vehicle"] {
            let r = parse(json!({"kind":kind,"style":"bus"})).unwrap();
            assert_eq!((&r.name[..], r.budget.triangles), (kind, 10_000));
            assert_eq!(r.commands, [json!({"op":"vehicle","style":"bus"})]);
        }
        let mut r = parse(json!({"kind":"car","style":"spaceship"})).unwrap();
        let e = assemble(&mut r).err().unwrap();
        let says = format!("{} {:?} {:?}", e.message, e.hint, e.fields);
        assert!(says.contains("pickup") && says.contains("tractor"), "{says}");
    }

    #[test]
    fn kinds_go_to_their_op() {
        let table = [Kind {
            kind: "animal",
            op: "animal",
            budget: "animal",
            sets: None,
        }];
        assert_eq!(route("animal", &table), (json!({"op":"animal"}), "animal"));
        assert_eq!(
            route("oak", &table),
            (json!({"op":"asset","kind":"oak"}), "prop")
        );
        for k in KINDS {
            assert!(schema::op_spec(k.op).is_some(), "{}", k.op);
            assert!(Budget::named(k.budget).is_some(), "{}", k.budget);
            if let Some((field, value)) = k.sets {
                let op = schema::op_spec(k.op).unwrap();
                let f = op.fields.iter().find(|f| f.name == field).unwrap();
                assert!(f.enum_values.contains(&value), "{field} {value}");
            }
            // All are offered.
            for text in [RECIPE_HINT.to_string(), listed_kinds()] {
                let named = text.contains(&format!("\"{}\"", k.kind));
                assert!(named, "{}: {text}", k.kind);
            }
        }
        let (c, budget) = route("car", KINDS);
        assert_eq!(
            (c, budget),
            (json!({"op":"vehicle","style":"car"}), "vehicle")
        );
        for (kind, species) in [("dog", "dog"), ("cat", "cat"), ("fox", "fox")] {
            let (c, budget) = route(kind, KINDS);
            assert_eq!((c["species"].as_str(), budget), (Some(species), "animal"));
        }
        let r = parse(json!({"kind":"dog","leg_length":0.2,"name":"Rex"})).unwrap();
        assert_eq!(
            r.commands,
            [json!({"op":"animal","species":"dog","name":"Rex","leg_length":0.2})]
        );
        assert_eq!(r.budget.triangles, 10_000);
        assert!(parse(json!({"kind":"dog","species":"dog"})).is_ok());
        let e = parse(json!({"kind":"dog","species":"cat"})).err().unwrap();
        assert_eq!(e.fields["field"], "species");
        let mut r = parse(json!({"kind":"dragon"})).unwrap();
        let e = assemble(&mut r).err().unwrap();
        let hint = e.hint.unwrap_or_default();
        assert!(
            ["dog", "cat", "fox", "car"]
                .iter()
                .all(|k| hint.contains(&format!("\"{k}\""))),
            "{hint}"
        );
        assert!(hint.contains("bus, truck") && agent_hint().contains("bus, truck"), "{hint}");
    }

    #[test]
    fn an_animals_coat_is_counted_and_its_species_kept() {
        assert_eq!(texture_work(&json!({"op":"animal"}), 1), (1 << 20, 0));
        let cards = |c: Value| texture_work(&c, 1);
        assert_eq!(
            cards(json!({"op":"hair_cards","bake":{"size":[4096,2048]}})),
            (3 << 23, 0)
        );
        assert_eq!(cards(json!({"op":"hair_cards","bake":{}})), (3 << 19, 0));
        assert_eq!(cards(json!({"op":"hair_cards"})), (0, 0));
        assert_eq!(cards(json!({"op":"hair_fur"})), (3 << 15, 0));
        let herd = vec![json!({"op":"animal"}); 33];
        let e = refuse_work(&herd, false).unwrap_err();
        assert_eq!(
            (e.code.as_str(), &e.body["failed_index"]),
            ("too_much_work", &json!(32))
        );
        // A car's two pictures.
        let side = |n: u32| u64::from(n) * u64::from(n);
        let car = side(meshforge::ops::VEHICLE_ATLAS) + side(meshforge::ops::VEHICLE_METAL);
        assert_eq!(texture_work(&json!({"op":"vehicle"}), 1), (car, 0));
        // Neither has a smaller picture to ask for: the way out is a copy.
        for op in ["vehicle", "animal"] {
            let e = refuse_work(&vec![json!({"op": op}); 33], false).unwrap_err();
            let hint = e.hint.unwrap_or_default();
            assert!(
                hint.contains("\"op\":\"duplicate\"") && !hint.contains("smaller"),
                "{hint}"
            );
        }
        // Followed to the letter, it gives a second one beside the first.
        let copies = |hint: &str| -> Vec<Value> {
            let first = hint.find('{').unwrap();
            let mut all = Vec::new();
            let mut rest = &hint[first..];
            while let Some(i) = rest.find('{') {
                let mut it = serde_json::Deserializer::from_str(&rest[i..]).into_iter();
                all.push(it.next().unwrap().unwrap());
                rest = &rest[i + it.byte_offset()..];
            }
            all
        };
        let mut car = vec![json!({"op":"vehicle"})];
        let [body, parent] = &copies(CAR_COPIES)[..] else {
            panic!("{CAR_COPIES}")
        };
        car.push(body.clone());
        for w in ["front_left", "front_right", "rear_left", "rear_right"] {
            let (w, mut c) = (format!("wheel_{w}"), body.clone());
            assert!(CAR_COPIES.contains(&w));
            c["object"] = json!(w);
            c["name"] = json!(format!("{w}_2"));
            car.push(c);
        }
        car.push(parent.clone());
        let mut dog = vec![json!({"op":"animal"})];
        dog.extend(copies(ANIMAL_COPIES));
        for (c, one, by) in [(car, 5, 3.0), (dog, 1, 1.0)] {
            let mut r =
                parse(json!({"commands": c, "budget": {"triangles": 30000, "bytes": 9000000}}))
                    .unwrap();
            let m = assemble(&mut r).unwrap_or_else(|e| panic!("{}", e.message));
            assert_eq!(failed(&m.reply), Vec::<String>::new(), "{}", m.reply);
            let names = visible(&m.session);
            assert_eq!(names.len(), 2 * one, "{names:?}");
            for n in names.iter().filter(|n| !n.ends_with("_2")) {
                let x = |n: &str| {
                    let o = m.session.object(n).unwrap();
                    let mesh = o.world_mesh("test", u64::MAX).unwrap();
                    mesh.bounding_box().unwrap().min[0]
                };
                let copy = format!("{n}_2");
                assert!((x(&copy) - x(n) - by).abs() < 1e-3, "{n}");
                let parent = |n: &str| m.session.object(n)?.node()?.parent.clone();
                assert_eq!(parent(&copy), parent(n).map(|p| p + "_2"), "{n}");
            }
        }
        let e = refuse_work(&[json!({"op":"generate_texture","size":8192})], false).unwrap_err();
        assert!(e.hint.unwrap_or_default().contains("smaller images"));
        // Whatever a fix tries, a dog stays a dog, and only what can help
        // is tried.
        let c = json!({"op":"animal","species":"dog","name":"rex"});
        let tried = |goal: &[&str]| {
            let goal: Vec<String> = goal.iter().map(|g| g.to_string()).collect();
            let tried = std::cell::RefCell::new(Vec::new());
            let fix = field_fix(&c, &goal, &|c| {
                tried.borrow_mut().push(c[0].clone());
                false
            });
            assert_eq!(fix, None);
            tried.into_inner()
        };
        assert_eq!(tried(&["triangles"]), Vec::<Value>::new());
        assert_eq!(tried(&["triangles", "file_size"]), Vec::<Value>::new());
        assert_eq!(tried(&["texture_size"]), Vec::<Value>::new());
        let coats = tried(&["file_size"]);
        assert!(!coats.is_empty());
        for mut t in coats {
            assert!(t["pattern"].is_string(), "{t}");
            t.as_object_mut().unwrap().remove("pattern");
            assert_eq!(t, c);
        }
    }

    /// An animal over its budget is told so in words, without trying fields
    /// that cannot help; a simpler one is offered only if it comes out whole.
    #[test]
    fn an_animal_over_budget_gets_a_quick_fix() {
        use std::sync::atomic::AtomicUsize;
        static BUILDS: AtomicUsize = AtomicUsize::new(0);
        fn counted(r: &mut Recipe) -> CliResult<Made> {
            BUILDS.fetch_add(1, Ordering::SeqCst);
            assemble(r)
        }
        // What it says, and how many builds that took.
        let fix = |budget: Value, id: &str| {
            let mut r = parse(json!({"kind":"dog","name":"rex","budget":budget})).unwrap();
            let mut m = assemble(&mut r).unwrap();
            assert_eq!(failed(&m.reply), [id], "{}", m.reply);
            BUILDS.store(0, Ordering::SeqCst);
            let hour = Duration::from_secs(3600);
            fixes(&r, &mut m, &Tries::new(Duration::ZERO, hour, counted));
            let value = check_of(&m.reply, id)["value"].to_string();
            (words_of(&m.reply, id), value, BUILDS.load(Ordering::SeqCst))
        };
        let (says, value, builds) = fix(json!({"triangles":5000}), "triangles");
        assert_eq!(builds, 1, "{says}");
        assert!(
            says.contains(&format!("raise its \"triangles\" to {value} or more")),
            "{says}"
        );
        let (_, recipe) = says.split_once("as commands: ").expect(&says);
        let mut r = parse(serde_json::from_str(recipe).unwrap()).unwrap();
        let m = assemble(&mut r).unwrap();
        assert_eq!(failed(&m.reply), Vec::<String>::new(), "{}", m.reply);
        assert_eq!(m.reply["creature"]["clips"], json!(["idle", "walk"]));

        for (budget, id, key) in [
            (json!({"triangles":1000}), "triangles", "triangles"),
            (json!({"texture":512}), "texture_size", "texture"),
        ] {
            let (says, value, builds) = fix(budget, id);
            assert_eq!(builds, 0, "{says}");
            let raise = format!("raise its \"{key}\" to {value} or more");
            assert!(
                says.contains(&raise) && !says.contains("commands"),
                "{says}"
            );
        }
    }

    /// `creature` holds what the exported file does, not what was built.
    #[test]
    fn creature_facts_come_from_the_file() {
        let made = |more: Value| {
            let mut c = vec![json!({"op":"animal","name":"rex"})];
            c.extend(more.as_array().unwrap().iter().cloned());
            let mut r = parse(json!({"name":"pet","budget":"animal","commands":c})).unwrap();
            assemble(&mut r).unwrap()
        };
        let plain = made(json!([])).reply["creature"].clone();
        assert_eq!(
            (&plain["materials"], &plain["texture_px"]),
            (&json!(1), &json!(1024))
        );

        // A saddle with a material and a spin of its own, and no walk.
        let m = made(json!([
            {"op":"create_primitive","kind":"cube","name":"saddle"},
            {"op":"set_material","object":"saddle","name":"leather","color":[0.4,0.2,0.1,1]},
            {"op":"keyframe","action":"spin","object":"saddle","frame":0,"transform":{"translation":[0,0,0]}},
            {"op":"keyframe","action":"spin","object":"saddle","frame":24,"transform":{"translation":[0,1,0]}},
            {"op":"delete_action","action":"walk"}]));
        let c = &m.reply["creature"];
        assert_eq!(c["materials"], 2);
        assert_eq!(
            c["triangles"].as_u64().unwrap(),
            plain["triangles"].as_u64().unwrap() + 12
        );
        assert_eq!(c["bytes"], m.glb.len());
        assert_eq!(
            (&c["clips"], &c["walk_speed_mps"]),
            (&json!(["idle"]), &Value::Null)
        );
        assert!(c.get("walk_clip").is_none() && c.get("far_object").is_none());

        // A clip made later is one of its clips.
        let m = made(json!([
            {"op":"keyframe","action":"nod","skeleton":"rex_rig","frame":0,"joints":{"head":{"euler":[0,0,0]}}},
            {"op":"keyframe","action":"nod","skeleton":"rex_rig","frame":12,"joints":{"head":{"euler":[20,0,0]}}}]));
        let c = &m.reply["creature"];
        assert_eq!(c["clips"], json!(["idle", "walk", "nod"]));
        assert!(c["walk_speed_mps"].as_f64().unwrap() > 0.0);
    }

    #[test]
    fn an_old_creature_json_is_named_and_kept() {
        let d = std::env::temp_dir().join(format!("meshforge-stale-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("creature.json");
        assert_eq!(stale_creature(&d, "rex"), None);
        for (text, stale) in [
            (r#"{"file":"rex.glb"}"#, true),
            ("not JSON", true),
            (r#"{"file":"bo.glb"}"#, false),
        ] {
            std::fs::write(&p, text).unwrap();
            let w = stale_creature(&d, "rex");
            assert_eq!(w.is_some(), stale, "{text}");
            assert!(w.is_none_or(|w| w.contains(&*p.to_string_lossy())));
            assert_eq!(std::fs::read_to_string(&p).unwrap(), text);
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// `creature` says what the files hold, whatever else the recipe does.
    #[test]
    fn an_animal_reports_what_it_wrote() {
        // More than the animal: the far version is made from all of it.
        let mut r = parse(json!({"name":"pet","budget":"animal","commands":[
            {"op":"animal","name":"rex"},
            {"op":"set_material","object":"rex","name":"rex_coat","roughness":0.9}]}))
        .unwrap();
        let mut warnings = Vec::new();
        let mut s = build(&mut r, &mut warnings).unwrap();
        assert!(animal_far(&r, &mut s).unwrap().is_none());
        let m = assemble(&mut r).unwrap();
        let c = &m.reply["creature"];
        assert_eq!(
            (&c["file"], &c["far"]["file"]),
            (&json!("pet.glb"), &json!("pet_far.glb"))
        );
        assert_eq!(c["bytes"], m.glb.len());
        assert_eq!(c["far"]["bytes"], m.far_glb.len());
        assert_eq!(c["far"]["triangles"], m.reply["far"]["triangles"]);
        assert_eq!(c["clips"], json!(["idle", "walk"]));

        let mut r =
            parse(json!({"commands":[{"op":"animal"},{"op":"animal","species":"fox"}]})).unwrap();
        let m = assemble(&mut r).unwrap();
        assert!(m.reply["creature"].is_null());
        let w = m.reply["warnings"].to_string();
        assert!(w.contains("2 animals"), "{w}");

        // Not the name of any model: its .json would be creature.json.
        for r in [
            json!({"kind":"dog","name":"Creature"}),
            json!({"kind":"crate","name":"creature"}),
            json!({"commands":[{"op":"animal"}],"name":" creature!"}),
        ] {
            let e = parse(r.clone())
                .err()
                .unwrap_or_else(|| panic!("{r} parsed"));
            assert_eq!(e.fields["field"], "name", "{r}");
            assert!(
                e.hint.as_ref().is_some_and(|h| h.contains("my_creature")),
                "{r}"
            );
        }
        assert!(parse(json!({"kind":"crate","name":"my_creature"})).is_ok());
        // No kind of that name: the usual answer.
        let e = assemble(&mut parse(json!({"kind":"creature"})).unwrap())
            .err()
            .unwrap();
        assert!(
            e.hint.unwrap_or_default().contains("\"dog\""),
            "{}",
            e.message
        );

        // Only what moves the animal itself moves both of its versions.
        let far = |c: Value| {
            let commands = json!([{"op":"animal","name":"rex"}, c]);
            let mut r = parse(json!({"budget":"animal","commands":commands})).unwrap();
            let mut s = build(&mut r, &mut Vec::new()).unwrap();
            animal_far(&r, &mut s).unwrap().is_some()
        };
        for (object, own) in [("rex", true), ("rex_far", false)] {
            let t = json!({"op":"transform","object":object,"target":"object","translate":[1,0,0]});
            assert_eq!(far(t), own, "{object}");
        }
    }

    /// Fields whose words speak of files or paths but that name none
    /// (reviewed by hand).
    const NOT_FILES: &[&str] = &[
        "uv_unwrap.method",
        "helix.output",
        "sweep.tight_turns",
        "pipe.tight_turns",
        "hair_stroke.brush",
        "bridge.interpolation",
    ];

    /// Every field of every op that could name a file is refused in a
    /// recipe, or reviewed above. A new one fails here until someone decides.
    #[test]
    fn no_op_field_reaches_a_file() {
        fn walk(at: &str, fields: &[schema::Field], open: &mut Vec<String>) {
            for f in fields {
                let id = format!("{at}.{}", f.name);
                let text = format!("{} {}", f.name.replace('_', " "), f.doc).to_lowercase();
                let speaks = text.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| {
                    matches!(
                        w,
                        "file"
                            | "files"
                            | "filename"
                            | "path"
                            | "paths"
                            | "uri"
                            | "uris"
                            | "url"
                            | "urls"
                            | "disk"
                            | "folder"
                            | "dir"
                            | "directory"
                            | "filesystem"
                    )
                });
                // Text, or a shape this test cannot see into. Base64 bytes,
                // numbers and points name nothing.
                let harmless = ["number", "int", "bool", "base64"]
                    .iter()
                    .any(|t| f.ty.starts_with(t));
                let refused = FILE_KEYS.contains(&f.name) && f.ty == "string";
                if speaks && !harmless && !refused && !NOT_FILES.contains(&id.as_str()) {
                    open.push(id.clone());
                }
                walk(&id, f.children, open);
            }
        }
        let mut open = Vec::new();
        for op in schema::OPS {
            walk(op.op, op.fields, &mut open);
        }
        for m in schema::MODIFIER_TYPES {
            walk(m.ty, m.fields, &mut open);
        }
        assert!(
            open.is_empty(),
            "do these name a file? refuse them (FILE_KEYS) or list them in NOT_FILES: {open:#?}"
        );
    }

    #[test]
    fn files_are_refused_at_any_depth() {
        let ok = json!({"op":"pipe","path":[[0,0,0],[0,1,0]],"radius":0.1});
        assert!(refuse_files(0, "pipe", "", &ok).is_ok());
        let e = refuse_files(2, "x", "", &json!({"a":[{"b":{"uri":"f.png"}}]})).unwrap_err();
        assert_eq!(e.fields["field"], "a[0].b.uri");
        assert_eq!(e.code, "file_access");
    }

    fn no_hurry() -> Tries {
        Tries::new(Duration::ZERO, Duration::from_secs(3600), assemble)
    }

    /// Runs a recipe, picture aside.
    fn made(recipe: Value) -> CliResult<(Recipe, Made)> {
        let mut r = parse(recipe)?;
        let mut m = assemble(&mut r)?;
        fixes(&r, &mut m, &no_hurry());
        Ok((r, m))
    }

    fn fix(m: &Made, id: &str) -> String {
        let c = m.reply["checks"].as_array().unwrap().iter();
        let c = c.filter(|c| c["id"] == id).map(|c| c["fix"].clone()).next();
        c.unwrap().as_str().unwrap_or_default().to_string()
    }

    /// Does what a kind recipe's fix says: the changed recipe.
    fn follow(recipe: &Value, fix: &str) -> Value {
        if let Some(i) = fix.find('{') {
            return serde_json::from_str(&fix[i..]).unwrap_or_else(|e| panic!("{e}: {fix}"));
        }
        let (field, to) = fix.split_once("\" to ").unwrap_or_else(|| panic!("{fix}"));
        let field = field.split('"').nth(1).unwrap();
        let mut r = recipe.clone();
        r[field] = serde_json::from_str(to.trim_end_matches(" or fewer")).unwrap();
        r
    }

    #[test]
    fn a_kinds_fixes_work_when_followed() {
        for (recipe, id, says) in [
            (
                json!({"kind":"fence","panels":32,"pickets":16}),
                "triangles",
                "lower \"",
            ),
            (
                json!({"kind":"barrel","budget":{"triangles":1000}}),
                "triangles",
                "lower \"",
            ),
            (
                json!({"kind":"barrel","budget":{"bytes":250000}}),
                "file_size",
                "lower \"",
            ),
            (
                json!({"kind":"chair","center":[1,2,3]}),
                "ground",
                "set \"center\" to [1,0,3]",
            ),
            (
                json!({"kind":"rock","seed":4,"name":"big stone","size":[2,1,2],"budget":{"triangles":300}}),
                "triangles",
                "\"commands\":[{\"op\":\"asset\",\"kind\":\"rock\"",
            ),
        ] {
            let (_, m) = made(recipe.clone()).unwrap();
            let before = failed(&m.reply);
            assert!(before.contains(&id.to_string()), "{recipe}: {before:?}");
            for id in &before {
                let f = fix(&m, id);
                let next = follow(&recipe, &f);
                let (_, m) = made(next.clone()).unwrap_or_else(|e| panic!("{f}: {}", e.message));
                assert!(
                    !failed(&m.reply).contains(id),
                    "{recipe} {id}: {f}\n{}",
                    m.reply
                );
                assert_eq!(
                    m.reply["budget"],
                    if recipe["budget"].is_null() {
                        "prop"
                    } else {
                        "custom"
                    }
                );
            }
            assert!(fix(&m, id).contains(says), "{}", fix(&m, id));
        }
    }

    /// The version for a distance shows less, so a fix that offers it says so,
    /// in the same words with `--agent`; one that only simplifies does not.
    #[test]
    fn a_fix_says_when_it_offers_the_simpler_version() {
        let fix_of = |recipe: Value, agent: bool| {
            let mut r = parse_for(recipe, false).unwrap();
            r.agent = agent;
            let mut m = assemble(&mut r).unwrap();
            fixes(&r, &mut m, &no_hurry());
            fix(&m, "triangles")
        };
        let rock = json!({"kind":"rock","seed":4,"size":[2,1,2],"budget":{"triangles":300}});
        let says = fix_of(rock.clone(), false);
        let words = "no field of this kind changes this; for the simpler version, meant for a distance, send the model as commands: {";
        assert!(says.starts_with(words), "{says}");
        let next = follow(&rock, &says);
        assert_eq!(next["commands"][0]["far"], json!(true), "{says}");
        assert_eq!(fix_of(rock, true), says);
        let (_, m) = made(next).unwrap();
        assert!(!failed(&m.reply).contains(&"triangles".to_string()));

        let axe = json!({"kind":"axe","budget":{"triangles":2400}});
        for agent in [false, true] {
            let says = fix_of(axe.clone(), agent);
            assert!(says.contains("as commands: {"), "{says}");
            let next = follow(&axe, &says);
            let far = &next["commands"][0]["far"];
            assert_eq!(says.contains(SIMPLER), *far == json!(true), "{says}");
        }
    }

    /// The commands a fix gives repair the model when they are added.
    #[test]
    fn a_command_recipes_fixes_work_when_added() {
        let cube = |n: &str, c: [f64; 3]| json!({"op":"create_primitive","kind":"cube","name":n,"size":0.5,"center":c});
        let paint = |n: &str| json!({"op":"set_material","object":n,"name":"red","color":[1,0,0]});
        let top = json!({"op":"select","object":"a","select":{"faces_facing":[0,1,0]}});
        for (ids, commands) in [
            (
                vec!["materials", "floating"],
                json!([
                    cube("a", [0.0, 0.25, 0.0]),
                    paint("a"),
                    cube("b", [0.0, 1.5, 0.0]),
                    cube("c", [2.0, 1.0, 0.0])
                ]),
            ),
            (
                vec!["ground"],
                json!([cube("a", [0.0, 1.0, 0.0]), paint("a")]),
            ),
            (
                vec!["open_surfaces"],
                json!([cube("a", [0.0, 0.25, 0.0]), paint("a"), top, {"op":"delete_faces","object":"a"}]),
            ),
            (
                vec!["inside_out"],
                json!([cube("a", [0.0, 0.25, 0.0]), paint("a"), {"op":"flip_normals","object":"a","target":"object"}]),
            ),
            (
                vec!["triangles"],
                json!([{"op":"create_primitive","kind":"uv_sphere","name":"a","radius":0.5,"segments":80,"rings":60,"center":[0,0.5,0]}, paint("a")]),
            ),
        ] {
            let (r, m) = made(json!({"commands": commands})).unwrap();
            assert_eq!(failed(&m.reply), ids);
            let mut all = r.commands.clone();
            for id in &ids {
                all.extend(run_of(&fix(&m, id)));
            }
            let (_, m) = made(json!({"commands": all})).unwrap_or_else(|e| panic!("{}", e.message));
            assert!(m.reply["ok"] == json!(true), "{ids:?}: {}", m.reply);
        }
    }

    #[test]
    fn fixes_move_whole_groups_and_paint_bare_faces_only() {
        let cube = |n: &str, s: f64, c: [f64; 3]| json!({"op":"create_primitive","kind":"cube","name":n,"size":s,"center":c});
        let paint =
            |n: &str, m: &str| json!({"op":"set_material","object":n,"name":m,"color":[1,0,0]});
        let follow = |r: &Recipe, m: &Made, id: &str| {
            let all = [&r.commands[..], &run_of(&fix(m, id))].concat();
            let (_, m) = made(json!({ "commands": all })).unwrap();
            assert!(m.reply["ok"] == json!(true), "{}", m.reply);
            m
        };
        let height = |m: &Made, n: &str| {
            let o = m.session.objects().iter().find(|o| o.name == n).unwrap();
            o.mesh.bounding_box().unwrap().min[1]
        };
        // Two parts on each other: both move, as two objects and as one.
        for join in [false, true] {
            let mut c = vec![
                cube("a", 0.5, [0.0, 0.25, 0.0]),
                paint("a", "red"),
                cube("b", 0.4, [0.0, 1.2, 0.0]),
                paint("b", "red"),
                cube("c", 0.2, [0.0, 1.5, 0.0]),
                paint("c", "red"),
            ];
            if join {
                c.push(json!({"op":"join","objects":["a","b","c"]}));
            }
            let (r, m) = made(json!({"commands": c})).unwrap();
            assert_eq!(failed(&m.reply), ["floating"]);
            let m = follow(&r, &m, "floating");
            if !join {
                assert!(
                    (height(&m, "b") - 0.5).abs() < 0.01 && (height(&m, "c") - 0.9).abs() < 0.01
                );
            }
        }
        // Twelve groups: words, three places and a count.
        let mut c = vec![cube("a", 0.5, [0.0, 0.25, 0.0]), paint("a", "red")];
        for i in 0..12 {
            let n = format!("b{i}");
            c.extend([cube(&n, 0.5, [f64::from(i), 3.0, 0.0]), paint(&n, "red")]);
        }
        let (_, m) = made(json!({"commands": c})).unwrap();
        let f = fix(&m, "floating");
        assert!(
            !f.contains("transform") && f.matches("centred at").count() == 3,
            "{f}"
        );
        assert!(f.contains("and 9 more"), "{f}");
        // Finished faces and a material called paint keep their look.
        let top = json!({"op":"select","object":"a","select":{"faces_facing":[0,1,0]}});
        let (r, m) = made(json!({"commands": [
            {"op":"create_primitive","kind":"cube","name":"a","size":0.5,"center":[0,0.25,0]},
            top, {"op":"set_material","object":"a","name":"paint","color":[0,0,1],"target":"selection"},
        ]}))
        .unwrap();
        assert_eq!(failed(&m.reply), ["materials"]);
        let m = follow(&r, &m, "materials");
        let mats = m.session.materials();
        assert_eq!(
            (mats.len(), &mats[0].name[..], mats[0].color),
            (2, "paint", [0.0, 0.0, 1.0, 1.0])
        );
        let mesh = &m.session.objects()[0].mesh;
        let layer = mesh
            .attr(meshforge::AttrDomain::Face, "material")
            .and_then(|a| a.as_i32())
            .unwrap();
        assert_eq!(mesh.faces().filter(|f| layer[f.index()] == 0).count(), 1);
        // One face turned round is turned back, not filled.
        let (r, m) = made(
            json!({"commands": [cube("a", 0.5, [0.0, 0.25, 0.0]), paint("a", "red"), top,
            {"op":"flip_normals","object":"a","target":"selection"}]}),
        )
        .unwrap();
        assert_eq!(failed(&m.reply), ["open_surfaces"]);
        let f = fix(&m, "open_surfaces");
        assert!(
            f.contains("recalculate_normals") && !f.contains("\"fill\""),
            "{f}"
        );
        follow(&r, &m, "open_surfaces");
    }

    #[test]
    fn work_over_the_caps_is_refused() {
        let refused = |c: Value| {
            let mut r = parse(json!({"commands": c})).unwrap();
            let e = assemble(&mut r).err().unwrap();
            assert_eq!(
                (e.exit.code(), &e.code[..]),
                (1, "too_much_work"),
                "{}",
                e.message
            );
            assert!(e.hint.is_some());
            e.body["failed_index"].clone()
        };
        assert_eq!(refused(json!([{"op":"set_limits","max_faces":9000000}])), 0);
        assert_eq!(
            refused(
                json!([{"op":"add_empty","name":"x"}, {"op":"generate_texture","preset":"wood","size":8192}])
            ),
            1
        );
        let ao = |samples: u64| json!({"op":"bake_ao","object":"a","size":1024,"samples":samples});
        assert_eq!(refused(json!([ao(64), ao(64), ao(1)])), 2);
        let light =
            json!({"op":"bake_lightmap","objects":["a","b"],"size":512,"samples":100,"bounces":3});
        assert_eq!(
            texture_work(&light, 9),
            (2 * 512 * 512, 2 * 512 * 512 * 100 * 4)
        );
    }

    /// Every object of a file: name, kind, parent and place.
    fn nodes(glb: &[u8]) -> Vec<(String, &'static str, Option<String>, [f64; 12])> {
        let s = import(glb, "m").unwrap();
        let mut out: Vec<_> = s
            .objects()
            .iter()
            .map(|o| {
                let (f, mut at) = (o.frame(), [0.0; 12]);
                at[..9].copy_from_slice(f.m.as_flattened());
                at[9..].copy_from_slice(&f.t);
                let parent = o.node().and_then(|n| n.parent.clone());
                (o.name.clone(), o.content().kind(), parent, at)
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Animation channels, by action name.
    fn motion(glb: &[u8]) -> Vec<(String, usize)> {
        let file = ModelFile {
            path: "m.glb".into(),
            format: Format::Glb,
            bytes: glb.to_vec(),
        };
        let doc = load::gltf_doc(&file).unwrap();
        let all = doc["animations"].as_array().into_iter().flatten();
        all.map(|a| {
            (
                a["name"].to_string(),
                a["channels"].as_array().unwrap().len(),
            )
        })
        .collect()
    }

    /// The far version has the model's nodes, by name, kind, parent and
    /// place, and its animations.
    fn same_nodes(m: &Made, what: &str) {
        let (near, far) = (nodes(&m.glb), nodes(&m.far_glb));
        assert_eq!(near.len(), far.len(), "{what}: {near:?}\n{far:?}");
        for (a, b) in near.iter().zip(&far) {
            assert_eq!((&a.0, a.1, &a.2), (&b.0, b.1, &b.2), "{what}");
            for (x, y) in a.3.iter().zip(&b.3) {
                assert!((x - y).abs() < 1e-5, "{what}: {a:?}\n{b:?}");
            }
        }
        assert_eq!(motion(&m.glb), motion(&m.far_glb), "{what}");
    }

    /// A body on wheels: each wheel under a hub, turning about its own
    /// centre. `linked`: the wheels share one mesh.
    fn cart(linked: bool) -> Vec<Value> {
        let mut c = vec![
            json!({"op":"create_primitive","kind":"uv_sphere","name":"body","radius":0.5,"segments":32,"rings":16,"center":[0,0.5,0]}),
            json!({"op":"transform","object":"body","target":"object","scale":[1.2,0.8,2.4]}),
            red("body"),
            json!({"op":"create_primitive","kind":"uv_sphere","name":"wheel","radius":0.3,"segments":32,"rings":16,"center":[0.6,0.3,0.7]}),
            red("wheel"),
            json!({"op":"set_origin","object":"wheel","to":"bbox_center"}),
            json!({"op":"add_empty","name":"hub","translate":[0.5,0.3,0.7]}),
            json!({"op":"parent","objects":"hub","to":"body"}),
            json!({"op":"parent","objects":"wheel","to":"hub"}),
        ];
        for (n, by) in [
            ("w2", [-1.2, 0.0, 0.0]),
            ("w3", [0.0, 0.0, -1.4]),
            ("w4", [-1.2, 0.0, -1.4]),
        ] {
            c.push(
                json!({"op":"duplicate","object":"wheel","name":n,"linked":linked,"translate":by}),
            );
        }
        c
    }

    fn at(m: &[u8], name: &str) -> [f64; 3] {
        let all = nodes(m);
        let n = all
            .iter()
            .find(|n| n.0 == name)
            .unwrap_or_else(|| panic!("{name}: {all:?}"));
        [n.3[9], n.3[10], n.3[11]]
    }

    fn close(a: [f64; 3], b: [f64; 3]) -> bool {
        a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-5)
    }

    #[test]
    fn near_and_far_have_the_same_nodes() {
        for linked in [false, true] {
            let (_, m) = made(json!({"budget":"vehicle","commands": cart(linked)})).unwrap();
            let what = format!("linked {linked}");
            assert!(m.reply["ok"] == json!(true), "{what}: {}", m.reply);
            assert_eq!(m.reply["triangles"], 5 * 960, "{what}");
            assert!(m.reply["far"]["triangles"].as_u64() <= Some(1200), "{what}");
            same_nodes(&m, &what);
            for glb in [&m.glb, &m.far_glb] {
                assert!(close(at(glb, "wheel"), [0.6, 0.3, 0.7]), "{what}");
                assert!(close(at(glb, "w4"), [-0.6, 0.3, -0.7]), "{what}");
            }
            // Linked wheels are one mesh in both files.
            for glb in [&m.glb, &m.far_glb] {
                let kinds = nodes(glb).iter().filter(|n| n.1 == "linked").count();
                assert_eq!(kinds, if linked { 4 } else { 0 }, "{what}");
            }
            // Read in again and made again: nothing moves.
            let again = json!([{"op":"import_gltf","data":crate::b64::encode(&m.glb)}]);
            let (_, n) = made(json!({"budget":"vehicle","commands":again})).unwrap();
            assert!(n.reply["ok"] == json!(true), "{what}: {}", n.reply);
            same_nodes(&n, &what);
            let (a, b) = (nodes(&m.glb), nodes(&n.glb));
            assert_eq!(a.len(), b.len(), "{what}");
            for (x, y) in a.iter().zip(&b) {
                assert_eq!((&x.0, x.1, &x.2), (&y.0, y.1, &y.2), "{what}");
                assert!(
                    x.3.iter().zip(&y.3).all(|(p, q)| (p - q).abs() < 1e-5),
                    "{x:?} {y:?}"
                );
            }
        }
    }

    /// One mesh under an empty: the empty's name is its own in both.
    #[test]
    fn a_lone_wheel_on_a_hub_keeps_its_names() {
        let c = json!([
            {"op":"create_primitive","kind":"uv_sphere","name":"wheel","radius":0.3,"segments":32,"rings":16,"center":[0,0.3,0]},
            red("wheel"),
            {"op":"set_origin","object":"wheel","to":"bbox_center"},
            {"op":"add_empty","name":"hub","translate":[0.1,0.3,0]},
            {"op":"parent","objects":"wheel","to":"hub"},
        ]);
        let (_, m) = made(json!({"name":"thing","commands":c})).unwrap();
        assert!(m.reply["ok"] == json!(true), "{}", m.reply);
        same_nodes(&m, "one wheel");
        assert!(close(at(&m.far_glb, "wheel"), [0.0, 0.3, 0.0]));
        assert!(close(at(&m.far_glb, "hub"), [0.1, 0.3, 0.0]));
    }

    #[test]
    fn near_and_far_have_the_same_motion() {
        for linked in [false, true] {
            let mut c = cart(linked);
            // Keyed where it was made, about its own centre, then put in place.
            c.extend([
                json!({"op":"create_primitive","kind":"uv_sphere","name":"spare","radius":0.3,"segments":32,"rings":16}),
                red("spare"),
                json!({"op":"keyframe","action":"spin","object":"spare","time":0,"transform":{"euler":[0,0,0]}}),
                json!({"op":"keyframe","action":"spin","object":"spare","time":1,"transform":{"euler":[90,0,0]}}),
                json!({"op":"set_transform","object":"spare","translate":[0.6,0.3,0]}),
                json!({"op":"parent","objects":"spare","to":"body"}),
            ]);
            // One wheel turns, and the body with the rest on it slides.
            for (t, a) in [(0, 0), (1, 90)] {
                c.push(json!({"op":"keyframe","action":"roll","object":"wheel","time":t,"transform":{"euler":[a,0,0]}}));
                c.push(json!({"op":"keyframe","action":"drive","object":"body","time":t,"transform":{"translation":[0,0,t]}}));
            }
            // Shown at another time than the start.
            c.push(json!({"op":"sample_action","action":"roll","time":0.5}));
            let (_, m) = made(json!({"budget":"vehicle","commands":c})).unwrap();
            let what = format!("animated, linked {linked}");
            same_nodes(&m, &what);
            assert_eq!(motion(&m.glb).len(), 3, "{what}");
            assert!(m.reply["ok"] == json!(true), "{what}: {}", m.reply);
            for glb in [&m.glb, &m.far_glb] {
                assert!(close(at(glb, "spare"), [0.6, 0.3, 0.0]), "{what}");
                // Placed first and keyed afterwards.
                assert!(close(at(glb, "wheel"), [0.6, 0.3, 0.7]), "{what}");
            }
        }
    }

    /// Repairs that turn faces: once for a shared mesh, whose copies stay
    /// linked.
    #[test]
    fn repairs_of_faces_keep_the_links() {
        let mut c = cart(true);
        c.push(json!({"op":"flip_normals","object":"wheel"}));
        let glb = glb_of(json!(c));
        let budget = check::Budget::named("vehicle").unwrap();
        let (broken, repairs) = check::broken_shape(&glb, "m", &budget, &Near::default()).unwrap();
        assert!(broken.iter().any(|b| b.0 == "inside_out"), "{broken:?}");
        assert_eq!(repairs.len(), 4, "one per copy: {repairs:?}");
        let mut s = import_linked(&glb, "m").unwrap();
        let kept = keep_nodes(&s, repairs);
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(run::apply_reply(&mut s, &kept[0]).unwrap()["ok"], true);
        let linked = s.objects().iter().filter(|o| link(o).is_some()).count();
        assert_eq!(linked, 4);
        let out = run::export_glb(&mut s).unwrap().0;
        let (broken, _) = check::broken_shape(&out, "m", &budget, &Near::default()).unwrap();
        assert!(!broken.iter().any(|b| b.0 == "inside_out"), "{broken:?}");
    }

    /// A hidden copy is in neither file, and its parent stays.
    #[test]
    fn a_left_out_copy_is_left_out_of_both() {
        for linked in [false, true] {
            let mut c = cart(linked);
            c.push(json!({"op":"set_visibility","object":"w3","hidden":true}));
            let (_, m) = made(json!({"budget":"vehicle","commands":c})).unwrap();
            same_nodes(&m, "hidden");
            assert_eq!(m.reply["triangles"], 4 * 960);
            assert!(nodes(&m.glb).iter().all(|n| n.0 != "w3"));
            assert!(nodes(&m.far_glb).iter().any(|n| n.0 == "hub"));
        }
    }

    /// A fix for a model with parents moves each thing once.
    #[test]
    fn a_tree_is_put_on_the_ground_as_one() {
        for linked in [false, true] {
            let mut c = cart(linked);
            c.push(json!({"op":"set_transform","object":"body","translate":[0,1,0]}));
            let (r, m) = made(json!({"budget":"vehicle","commands":c})).unwrap();
            assert_eq!(failed(&m.reply), ["ground"]);
            let f = run_of(&fix(&m, "ground"));
            assert_eq!(f.len(), 1, "{f:?}");
            let all = [&r.commands[..], &f].concat();
            let (_, m) = made(json!({"budget":"vehicle","commands":all})).unwrap();
            assert!(m.reply["ok"] == json!(true), "{}", m.reply);
            same_nodes(&m, "raised");
        }
    }

    /// A keyed wheel is written without its parent, but follows it in the
    /// session the fix runs in: it is not moved twice.
    #[test]
    fn a_ground_fix_moves_a_keyed_wheel_once() {
        for linked in [false, true] {
            let mut c = cart(linked);
            for (t, a) in [(0, 0), (1, 90)] {
                c.push(json!({"op":"keyframe","action":"roll","object":"w2","time":t,"transform":{"euler":[a,0,0]}}));
            }
            c.push(json!({"op":"set_transform","object":"body","translate":[0,-0.05,0]}));
            let (r, m) = made(json!({"budget":"vehicle","commands":c})).unwrap();
            assert_eq!(failed(&m.reply), ["ground"], "{}", m.reply);
            let f = run_of(&fix(&m, "ground"));
            let all = [&r.commands[..], &f].concat();
            let (_, n) = made(json!({"budget":"vehicle","commands":all})).unwrap();
            assert!(n.reply["ok"] == json!(true), "{}", n.reply);
            same_nodes(&n, "raised");
            for name in ["body", "hub", "wheel", "w2", "w3", "w4"] {
                let (a, b) = (at(&m.glb, name), at(&n.glb, name));
                assert!(
                    close([a[0], a[1] + 0.05, a[2]], b),
                    "{name}: {a:?} {b:?}; {f:?}"
                );
            }
        }
    }

    const WHEELS: [&str; 4] = [
        "wheel_front_left",
        "wheel_front_right",
        "wheel_rear_left",
        "wheel_rear_right",
    ];

    /// The middle of an object's vertices' box, in the scene.
    fn middle(glb: &[u8], name: &str) -> [f64; 3] {
        let s = import(glb, "m").unwrap();
        let m = s.object(name).unwrap().world_mesh("test", u64::MAX);
        let b = m.unwrap().bounding_box().unwrap();
        [0, 1, 2].map(|k| 0.5 * (f64::from(b.min[k]) + f64::from(b.max[k])))
    }

    /// The far version passes its own checks: simple enough and not broken.
    fn far_is_whole(m: &Made, what: &str) {
        let bad = failed(&m.reply);
        assert!(
            !bad.iter().any(|f| f.starts_with("far")),
            "{what}: {}",
            m.reply
        );
    }

    /// Every wheel is a node under the body with its origin at its hub, where
    /// `want` has it, in both files. `simplified`: the far version's shapes
    /// are, so the middle of a wheel's box may lie a little off its hub.
    fn hubs(m: &Made, want: impl Fn(&str) -> [f64; 3], simplified: bool, what: &str) {
        same_nodes(m, what);
        for (glb, loose) in [(&m.glb, false), (&m.far_glb, simplified)] {
            let all = nodes(glb);
            assert!(all.iter().any(|n| n.0 == "body"), "{what}: {all:?}");
            for w in WHEELS {
                let n = all.iter().find(|n| n.0 == w).unwrap();
                assert_eq!(n.2.as_deref(), Some("body"), "{what}: {w}");
                let (hub, mid, to) = (at(glb, w), middle(glb, w), want(w));
                let size = to[1];
                let off = |a: [f64; 3], k: usize, b: [f64; 3]| (a[k] - b[k]).abs() / size;
                assert!(
                    (0..3).all(|k| off(hub, k, to) < 1e-5),
                    "{what}: {w} at {hub:?}, not {to:?}"
                );
                // Along the axle a tyre reaches further out than in.
                let most = if loose { [0.2; 3] } else { [0.02, 1e-3, 1e-3] };
                assert!(
                    (0..3).all(|k| off(mid, k, hub) < most[k]),
                    "{what}: {w} at {hub:?}, its middle {mid:?}"
                );
            }
        }
    }

    /// The vehicles besides the car.
    const STYLES: [&str; 6] = ["pickup", "van", "bus", "truck", "sports", "tractor"];

    /// A vehicle from end to end, at its defaults and at the ends of its
    /// sliders: every check passes, and both files have their wheels on
    /// nodes of their own at the hubs.
    #[test]
    fn a_vehicle_is_made_with_wheels_that_turn() {
        let parts = |o: Value| {
            let mut r =
                json!({"kind":"vehicle","roof_rack":true,"spoiler":true,"spare_wheel":true});
            r.as_object_mut()
                .unwrap()
                .extend(o.as_object().unwrap().clone());
            r
        };
        let mut cases = vec![
            json!({"kind":"vehicle"}),
            json!({"kind":"car"}),
            json!({"kind":"vehicle","name":"taxi","color":"yellow","length":3.6,"seed":2}),
            parts(json!({})),
            parts(json!({"length":0.05})),
            parts(json!({"length":100})),
        ];
        for style in STYLES {
            cases.push(json!({"kind":"car","style":style}));
            cases.push(parts(json!({"style":style,"seed":2})));
            cases.push(parts(json!({"style":style,"seed":1,"length":0.05})));
            cases.push(parts(json!({"style":style,"length":100})));
            for (w, c, r) in [(0.75, 1.4, 2.5), (1.35, 0.7, 0.7)] {
                cases.push(parts(
                    json!({"style":style,"wheel_size":w,"cabin_height":c,"ride_height":r}),
                ));
            }
        }
        for w in [0.75, 1.35] {
            for c in [0.7, 1.4] {
                for r in [0.7, 2.5] {
                    cases.push(parts(
                        json!({"wheel_size":w,"cabin_height":c,"ride_height":r,"seed":1}),
                    ));
                }
            }
        }
        all_pass(&cases, |recipe, out| {
            let (r, m) = made(recipe.clone()).unwrap();
            // The hubs of the vehicle as the op builds it.
            let built = glb_of(json!(r.commands));
            hubs(&m, |w| at(&built, w), false, &recipe.to_string());
            println!(
                "{recipe}: {} triangles, far {}, {} bytes",
                m.reply["triangles"],
                m.reply["far"]["triangles"],
                m.glb.len()
            );
            if m.reply["ok"] != json!(true) {
                out.push(format!("{recipe}: {:?} {}", failed(&m.reply), m.reply));
            }
            // Well inside the budget of 2,000,000 bytes.
            if m.glb.len() > 1_000_000 {
                out.push(format!("{recipe}: {} bytes", m.glb.len()));
            }
            // Taken as it was built, not simplified.
            let own = import(&built_far(&r).unwrap(), "m").unwrap();
            if m.reply["far"]["triangles"] != json!(triangles(&own)) {
                out.push(format!("{recipe}: the far version was simplified"));
            }
        });
    }

    /// A car and a dog in one model: both files hold both, the wheels on
    /// their hubs and the dog on its skeleton, and `creature` is the dog's.
    #[test]
    fn a_car_and_a_dog_share_a_model() {
        let car = json!({"op":"vehicle","color":"blue"});
        let dog = json!({"op":"animal","name":"rex"});
        let beside = json!({"op":"set_transform","object":"rex","translate":[2,0,0]});
        let alone = glb_of(json!([car]));
        let model = |budget: Value, c: Value| {
            let recipe = json!({"name":"street","budget":budget,"commands":c});
            let mut r = parse(recipe).unwrap();
            assemble(&mut r).unwrap()
        };
        for c in [json!([car, dog, beside]), json!([dog, beside, car])] {
            let m = model(json!({"triangles":20000,"bytes":4000000}), c.clone());
            println!("{} {}", m.reply["triangles"], m.reply["far"]);
            assert_eq!(failed(&m.reply), Vec::<String>::new(), "{c}: {}", m.reply);
            hubs(&m, |w| at(&alone, w), true, "with a dog");
            for f in [&m.glb, &m.far_glb] {
                let x = middle(f, "rex")[0];
                assert!((x - 2.0).abs() < 0.1, "{c}: rex at {x}");
                let s = import(f, "m").unwrap();
                assert!(s.object("rex").unwrap().skeleton.is_some(), "{c}");
                let clips: Vec<String> = motion(f).into_iter().map(|m| m.0).collect();
                assert_eq!(clips, ["\"idle\"", "\"walk\""], "{c}");
            }
            let creature = &m.reply["creature"];
            assert_eq!(creature["species"], "dog");
            assert_eq!(creature["clips"], json!(["idle", "walk"]));
            assert!(creature["walk_speed_mps"].as_f64().unwrap() > 0.0);
            assert_eq!(creature["triangles"], m.reply["triangles"]);
            assert_eq!(creature["far"]["triangles"], m.reply["far"]["triangles"]);
        }
        // Each budget is for one of them.
        for budget in ["vehicle", "animal"] {
            let m = model(json!(budget), json!([car, dog, beside]));
            assert!(
                failed(&m.reply).contains(&"triangles".to_string()),
                "{budget}"
            );
        }
    }

    /// The far version made by simplifying keeps the hubs too: a vehicle
    /// among other commands, read from a file, or already animated.
    #[test]
    fn a_vehicle_among_others_keeps_its_hubs() {
        let car = json!({"op":"vehicle","color":"blue"});
        let sign = json!({"op":"create_primitive","kind":"cube","name":"sign","size":[0.3,1,0.1],"center":[2,0.5,0]});
        let glb = glb_of(json!([car]));
        for (what, c) in [
            ("with a sign", json!([car, sign, red("sign")])),
            (
                "from a file",
                json!([{"op":"import_gltf","data":crate::b64::encode(&glb)}]),
            ),
            (
                "placed",
                json!([car, {"op":"set_transform","object":"body","translate":[1,0,2]}]),
            ),
            (
                "another action",
                json!([car, sign, red("sign"),
                    {"op":"keyframe","action":"wave","object":"sign","time":0,"transform":{"euler":[0,0,0]}},
                    {"op":"keyframe","action":"wave","object":"sign","time":1,"transform":{"euler":[0,45,0]}}]),
            ),
        ] {
            let (_, m) = made(json!({"budget":"vehicle","commands":c})).unwrap();
            let by = if what == "placed" {
                [1.0, 0.0, 2.0]
            } else {
                [0.0; 3]
            };
            let want = |w: &str| {
                let h = at(&glb, w);
                [h[0] + by[0], h[1], h[2] + by[2]]
            };
            hubs(&m, want, true, what);
            far_is_whole(&m, what);
        }
        // Wheels placed first and keyed afterwards: on their own in both
        // files, each still at its hub.
        let mut c = vec![
            car,
            json!({"op":"set_transform","object":"body","translate":[1,0,2]}),
        ];
        for w in WHEELS {
            for (t, a) in [(0, 0), (1, 90)] {
                c.push(json!({"op":"keyframe","action":"roll","object":w,"time":t,"transform":{"euler":[a,0,0]}}));
            }
        }
        let (_, m) = made(json!({"budget":"vehicle","commands":c})).unwrap();
        same_nodes(&m, "keyed");
        far_is_whole(&m, "keyed");
        assert_eq!(motion(&m.glb), [("\"roll\"".to_string(), 4)]);
        for w in WHEELS {
            let mut hub = at(&glb, w);
            hub[0] += 1.0;
            hub[2] += 2.0;
            for f in [&m.glb, &m.far_glb] {
                assert!(close(at(f, w), hub), "{w}: {:?}, not {hub:?}", at(f, w));
            }
        }
    }

    #[test]
    fn instances_are_counted_checked_and_kept() {
        let ground = json!({"op":"create_primitive","kind":"cube","name":"ground","size":[10,0.2,10],"center":[0,0.1,0]});
        let scatter = |rock: Value, n: u64| {
            json!([ground, red("ground"), rock, red("rock"),
                {"op":"scatter","objects":"rock","on":"ground","name":"rocks","count":n,"seed":1}])
        };
        let ball = |seg: u64| json!({"op":"create_primitive","kind":"uv_sphere","name":"rock","radius":0.1,"segments":seg,"rings":seg / 2,"center":[0,0.3,0]});
        let (_, m) = made(json!({"commands": scatter(ball(12), 20)})).unwrap();
        same_nodes(&m, "rocks");
        // The rock itself, 20 copies, and the ground.
        assert_eq!(m.reply["triangles"], 21 * 12 * 2 * 5 + 12);
        assert!(nodes(&m.far_glb)
            .iter()
            .any(|n| n.0 == "rocks" && n.1 == "instances"));
        // Stored once, but drawn too often.
        let mut r = parse(json!({"commands": scatter(ball(64), 1000)})).unwrap();
        let e = assemble(&mut r).err().unwrap();
        assert_eq!(
            (e.exit.code(), &e.code[..]),
            (1, "too_much_work"),
            "{}",
            e.message
        );
    }

    /// Every export is refused and no import takes a file's name.
    #[test]
    fn a_recipe_neither_writes_nor_reads_files() {
        let ops = |start: &str| -> Vec<&'static str> {
            let all = schema::OPS.iter().map(|o| o.op);
            all.filter(|o| o.starts_with(start)).collect()
        };
        let exports = ops("export_");
        for op in [
            "export_glb",
            "export_stl",
            "export_obj",
            "export_ply",
            "export_3mf",
        ] {
            assert!(exports.contains(&op), "{op}");
        }
        for op in exports {
            for c in [json!({"op": op, "path": "stolen"}), json!({"op": op})] {
                let c = json!([block("a", json!(0.5), json!([0, 0.25, 0])), c]);
                let mut r = parse(json!({ "commands": c })).unwrap();
                let e = build(&mut r, &mut Vec::new()).map(|_| ()).expect_err(op);
                assert_eq!((e.exit.code(), &e.code[..]), (1, "file_access"), "{op}");
                assert_eq!(e.body["failed_index"], 1, "{op}");
                assert!(
                    e.message.contains(&format!("command 1 ({op})")),
                    "{}",
                    e.message
                );
                let hint = e.hint.unwrap_or_default();
                assert!(hint.contains(&format!("leave {op} out")), "{hint}");
            }
        }
        let imports = ops("import_");
        assert!(imports.contains(&"import_ply"));
        for op in imports {
            for key in FILE_KEYS {
                let mut r = parse(json!({"commands": [{"op": op, (*key): "secret.ply"}]})).unwrap();
                let e = build(&mut r, &mut Vec::new()).err().unwrap();
                assert_eq!(e.code, "file_access", "{op} {key}: {}", e.message);
            }
        }
        // An export that does not exist is still a mistake.
        let mut r = parse(json!({"commands": [{"op":"export_fbx"}]})).unwrap();
        assert!(build(&mut r, &mut Vec::new()).is_err());
    }

    #[test]
    fn a_failed_command_has_the_callers_index() {
        let mut r = parse(json!({"seed": 5, "commands": [
            {"op":"add_empty","name":"x"}, {"op":"asset","kind":"chair","name":"c"}, {"op":"asset","kind":"barrel","name":"b"},
            {"op":"add_empty","name":"y"}, {"op":"extrude","object":"nope","distance":1}]}))
        .unwrap();
        let e = assemble(&mut r).err().unwrap();
        assert_eq!(e.body["failed_index"], 4, "{}", e.message);
        assert!(e.message.contains("command 4"), "{}", e.message);
        assert!(r.commands.iter().all(|c| c.get("seed").is_none()));
    }

    #[test]
    fn time_and_memory_have_a_limit() {
        let t = Duration::from_secs;
        let l = Limits {
            time: t(60),
            rss_kib: 2 << 20,
        };
        assert_eq!(over(t(59), 2 << 20, &l), None);
        assert!(over(t(60), 0, &l).is_some_and(|w| w.contains("60 seconds")));
        assert!(over(t(1), (2 << 20) + 1, &l).is_some_and(|w| w.contains("2 GB")));
        let l = Limits {
            time: t(60),
            rss_kib: AGENT_RSS_KIB,
        };
        assert_eq!(over(t(1), AGENT_RSS_KIB, &l), None);
        let w = over(t(1), AGENT_RSS_KIB + 1, &l).unwrap();
        assert!(w.contains("900 MB of memory"), "{w}");
        assert!(stop_hint(&w).contains("smaller images"));
        for h in [stop_hint(&w), stop_hint("60 seconds")] {
            assert!(h.contains("two recipes") && !h.contains("--"), "{h}");
        }
    }

    /// Words no error may use towards someone who only writes recipes.
    fn followable(e: &CliError, agent: bool, what: &str) {
        let hint = e.hint.clone().unwrap_or_default();
        assert!(!hint.is_empty(), "{what}: no hint");
        let mut no = vec![
            "set_limits",
            "max_faces",
            "max_total_faces",
            "--max",
            "--in ",
            "--object",
            "include_hidden",
            "\"op\":\"query\"",
            "list_checkpoints",
            "session",
            "resend the whole batch",
            "\"path\":",
        ];
        if agent {
            no.extend(["--", "meshforge ops", "load_image, then", "base64"]);
        }
        let body = Value::Object((*e.body).clone()).to_string();
        for w in no {
            for text in [&e.message, &hint, &body] {
                assert!(!text.contains(w), "{what}: '{w}' in: {text}");
            }
        }
        for text in [&e.message, &hint] {
            let own = |b: &str| b.is_empty() || b.ends_with([' ', '(']);
            let mut at = text.match_indices("query ").map(|m| m.0);
            assert!(!at.any(|i| own(&text[..i])), "{what}: a query in: {text}");
        }
    }

    /// Every way a recipe can go wrong gives advice for a recipe.
    #[test]
    fn hints_are_for_whoever_writes_the_recipe() {
        let cube = json!({"op":"create_primitive","kind":"cube","name":"a","size":0.5,"center":[0,0.25,0]});
        let ball = |n: &str| json!({"op":"create_primitive","kind":"uv_sphere","name":n,"radius":0.5,"segments":440,"rings":440});
        for (code, field, c) in [
            (
                "budget_exceeded",
                "segments",
                json!([{"op":"create_primitive","kind":"uv_sphere","segments":2000,"rings":2000}]),
            ),
            (
                "budget_exceeded",
                "",
                json!([ball("a"), ball("b"), ball("c")]),
            ),
            (
                "budget_exceeded",
                "",
                json!([ball("a"), {"op":"array","object":"a","count":2,"offset":[1,0,0]}]),
            ),
            (
                "budget_exceeded",
                "",
                json!([ball("a"), {"op":"subdivide","object":"a","levels":1}]),
            ),
            (
                "budget_exceeded",
                "",
                json!([cube, {"op":"set_modifiers","object":"a","modifiers":[{"type":"array","count":300,"offset":[1,0,0]}]}, {"op":"subdivide","object":"a","levels":4}]),
            ),
            (
                "face_not_found",
                "",
                json!([cube, {"op":"extrude","object":"a","faces":[99],"distance":1}]),
            ),
            // Ids of a mesh that had more of them.
            (
                "face_not_found",
                "",
                json!([cube, {"op":"delete_faces","object":"a","faces":[2]}, {"op":"extrude","object":"a","faces":[2],"distance":1}]),
            ),
            (
                "vertex_not_found",
                "",
                json!([cube, {"op":"delete_faces","object":"a","faces":[0,1,2,3]}, {"op":"transform","object":"a","vertices":[99],"translate":[0,1,0]}]),
            ),
            (
                "edge_not_found",
                "",
                json!([cube, {"op":"bevel","object":"a","edges":[[0,6]],"width":0.1}]),
            ),
            (
                "invalid_argument",
                "",
                json!([cube, {"op":"select","object":"a","select":{"tag":"lid"}}]),
            ),
            (
                "invalid_argument",
                "",
                json!([cube, {"op":"fill","object":"a","loops":[0]}]),
            ),
            (
                "vertex_not_found",
                "",
                json!([cube, {"op":"transform","object":"a","vertices":[99],"translate":[0,1,0]}]),
            ),
            (
                "empty_selection",
                "",
                json!([cube, {"op":"extrude","object":"a","distance":1}]),
            ),
            (
                "unknown_object",
                "",
                json!([cube, {"op":"extrude","object":"b","distance":1}]),
            ),
            (
                "unknown_object",
                "",
                json!([{"op":"extrude","object":"b","distance":1}]),
            ),
            ("object_exists", "", json!([cube, cube])),
            (
                "object_exists",
                "",
                json!([cube, {"op":"create_primitive","kind":"cube","name":"b"}, {"op":"rename_object","object":"b","name":"a"}]),
            ),
            (
                "unknown_checkpoint",
                "",
                json!([cube, {"op":"checkpoint","name":"one"}, {"op":"restore","name":"zzzzzzzzz"}]),
            ),
            ("nothing_to_undo", "", json!([{"op":"undo"}])),
            ("parse", "op", json!([cube, {"op":"set_limit"}])),
            ("parse", "op", json!([{"op":"export_gl"}])),
            ("parse", "op", json!([{"op":"torus"}])),
            ("parse", "", json!([{"op":"extrude","distance":1}])),
            ("parse", "", json!([{"kind":"cube"}])),
            ("parse", "", json!(["cube"])),
            (
                "parse",
                "",
                json!([cube, {"op":"bevel","object":"a","widht":1}]),
            ),
            (
                "invalid_argument",
                "",
                json!([cube, {"op":"set_material","object":"a","name":"m","base_color_texture":{"image":"i"}}]),
            ),
            // With --agent the bytes themselves are refused, before that.
            (
                "invalid_argument",
                "data",
                json!([{"op":"load_image","name":"i","data":"AAAA"}]),
            ),
            (
                "invalid_argument",
                "data",
                json!([{"op":"load_font","name":"f","data":"AAAA"}]),
            ),
            (
                "too_much_work",
                "",
                json!([{"op":"set_limits","max_faces":9}]),
            ),
            ("export", "", json!([])),
            (
                "export",
                "",
                json!([cube, {"op":"set_visibility","object":"a","hidden":true}]),
            ),
        ] {
            for agent in [false, true] {
                let mut r = parse_for(json!({ "commands": c }), agent).unwrap();
                let e = assemble(&mut r)
                    .err()
                    .unwrap_or_else(|| panic!("{c} was made"));
                let e = for_the_writer(e, agent);
                println!("{agent} {c}\n  {}\n  {:?}", e.message, e.hint);
                let code = match field {
                    "data" if agent => "raw_data",
                    _ => code,
                };
                assert_eq!(e.code, code, "{c}: {}", e.message);
                if !field.is_empty() {
                    assert_eq!(e.fields["field"], field, "{c}");
                }
                if code == "too_much_work" {
                    // It names the command that was sent.
                    assert!(e.message.contains("command 0 (set_limits)"));
                    continue;
                }
                followable(&e, agent, &c.to_string());
                if e.message.contains("op: unknown variant") {
                    // The list of ops: those a recipe can use.
                    assert!(e.message.contains("`extrude`"), "{}", e.message);
                    for (op, there) in [("export_glb", false), ("load_image", !agent)] {
                        assert_eq!(e.message.contains(op), there, "{op}: {}", e.message);
                    }
                }
                if code == "budget_exceeded" {
                    let h = e.hint.unwrap_or_default();
                    assert!(
                        h.contains("two recipes") || h.contains("simpler objects"),
                        "{h}"
                    );
                    assert!(e.message.contains("over the limit"), "{}", e.message);
                }
            }
        }
        for r in [
            json!({}),
            json!(3),
            json!({"kind":"barrel","budget":"big"}),
            json!({"kind":"dragon"}),
            json!({"kind":"barrel","hops":2}),
            json!({"kind":"barrel","path":"x"}),
        ] {
            for agent in [false, true] {
                let e = parse_for(r.clone(), agent).and_then(|mut r| assemble(&mut r).map(|_| ()));
                let e = for_the_writer(e.unwrap_err(), agent);
                followable(&e, agent, &r.to_string());
                assert!(!e.message.contains("command 0"), "{}", e.message);
                assert!(!e.body.contains_key("failed_index"), "{r}");
            }
        }
        for k in KINDS {
            assert!(agent_hint().contains(k.kind), "{}", k.kind);
        }
    }

    /// The hint for a missing image, followed to the letter, for every map
    /// of a material, and when there are images already.
    #[test]
    fn a_missing_image_is_made_as_the_hint_says() {
        let slots = schema::op_spec("set_material").unwrap().fields.iter();
        let slots: Vec<&str> = slots
            .filter(|f| f.name.ends_with("_texture"))
            .map(|f| f.name)
            .collect();
        assert!(slots.len() >= 5, "{slots:?}");
        let bark = json!({"op":"generate_texture","preset":"bark","name":"skin","size":16});
        for slot in slots {
            for first in [vec![], vec![bark.clone()]] {
                let uv = json!({"op":"uv_unwrap","object":"a"});
                let mut c = [vec![block("a", json!(0.5), json!([0, 0.25, 0])), uv], first].concat();
                let paint =
                    json!({"op":"set_material","object":"a","name":"m",(slot):{"image":"skin"}});
                c.push(paint.clone());
                let run = |c: &[Value]| {
                    let mut r = parse_for(json!({ "commands": c }), true).unwrap();
                    assemble(&mut r).map(|_| ())
                };
                let e = run(&c).expect_err(slot);
                let h = e.hint.unwrap_or_default();
                let mut c = c;
                let mut paint = c.pop().unwrap();
                let text = match h.strip_prefix("put ") {
                    Some(t) => {
                        let mut json = serde_json::Deserializer::from_str(t).into_iter::<Value>();
                        c.push(json.next().unwrap().unwrap());
                        &t[json.byte_offset()..]
                    }
                    None => &h[..],
                };
                assert_eq!(
                    h.starts_with("put "),
                    c.len() == 3 && c[2]["preset"] == "wood",
                    "{h}"
                );
                let name = text
                    .split("\"image\":\"")
                    .nth(1)
                    .unwrap_or_else(|| panic!("{h}"));
                let name = name.split('"').next().unwrap();
                let map = match slot {
                    "normal_texture" => "_normal",
                    "occlusion_texture" | "metallic_roughness_texture" => "_orm",
                    _ => "_base_color",
                };
                assert!(name.ends_with(map), "{slot}: {h}");
                paint[slot]["image"] = json!(name);
                c.push(paint);
                run(&c).unwrap_or_else(|e| panic!("{slot}: {h}\n{}", e.message));
            }
        }
    }

    /// Text that is not UTF-8 is the recipe's own fault.
    #[test]
    fn an_io_error_blames_the_right_side() {
        for agent in [false, true] {
            let e =
                CliError::io("cannot read commands from stdin: stream did not contain valid UTF-8");
            let h = for_the_writer(e, agent).hint.unwrap();
            assert!(h.contains("UTF-8"), "{h}");
        }
        let full = std::io::Error::from(std::io::ErrorKind::OutOfMemory);
        for m in [
            full.to_string(),
            "Cannot allocate memory (os error 12)".into(),
        ] {
            let e = CliError::io(format!("cannot read commands from stdin: {m}"));
            let h = for_the_writer(e, true).hint.unwrap();
            assert!(h.contains("shorter recipe"), "{h}");
        }
        let e = for_the_writer(CliError::io("cannot write 'x': no space"), true);
        assert!(e.hint.unwrap().contains("not the cause"));
    }

    /// `--agent` allows less: what fits into its memory.
    #[test]
    fn an_agents_images_are_smaller() {
        let refused = |c: Value, agent: bool| {
            let r = parse_for(json!({ "commands": c }), agent).unwrap();
            refuse(&r).err()
        };
        let wood = |s: u32| json!({"op":"generate_texture","preset":"wood","size":s});
        let field =
            |i: usize| json!({"name":format!("f{i}"),"layers":[{"pattern":{"type":"noise"}}]});
        let fields = |n: usize| (0..n).map(field).collect::<Vec<_>>();
        let tall = json!([{"op":"generate_texture","recipe":{"size":2048,"height_px":4096,"fields":fields(1)}}]);
        let many =
            |s: u32| json!([{"op":"generate_texture","size":s,"recipe":{"fields":fields(32)}}]);
        assert!(texture_bytes(&many(64)[0]).is_some());
        for (c, ok, says) in [
            (json!([wood(2048)]), true, ""),
            (json!([wood(2049)]), false, "2048 x 2048"),
            (json!([wood(4096)]), false, "2048 x 2048"),
            (tall, false, "2048 x 2048"),
            (
                json!([{"op":"bake_ao","object":"a","width":1024,"height":8192,"samples":1}]),
                false,
                "2048 x 2048",
            ),
            (
                json!([{"op":"bake_lightmap","size":2049,"samples":1}]),
                false,
                "2048 x 2048",
            ),
            (
                json!([{"op":"bake_lightmap","objects":["a","b","c"],"size":2048,"samples":1,"bounces":0}]),
                true,
                "",
            ),
            (Value::from(vec![wood(1024); 16]), true, ""),
            (
                Value::from(vec![wood(1024); 17]),
                false,
                "sixteen of 1024 x 1024",
            ),
            // Three images each.
            (
                json!([{"op":"hair_cards","object":"h","bake":{"size":[4096,2048]}}]),
                false,
                "2048 x 2048",
            ),
            (
                json!([{"op":"hair_cards","object":"h","bake":{"size":[2048,2048]}}]),
                true,
                "",
            ),
            (
                Value::from(vec![
                    json!({"op":"hair_cards","object":"h","bake":{"size":[2048,1024]}});
                    3
                ]),
                false,
                "sixteen of 1024 x 1024",
            ),
            (
                json!([{"op":"hair_fur","object":"a","texture":{"size":2048}}]),
                true,
                "",
            ),
            (many(2048), false, "too much memory"),
            (many(1024), true, ""),
        ] {
            assert!(refused(c.clone(), false).is_none(), "{c}");
            let e = refused(c.clone(), true);
            assert_eq!(e.is_none(), ok, "{c}");
            if let Some(e) = e {
                assert_eq!(e.code, "too_much_work");
                assert!(e.message.contains(says), "{}", e.message);
                assert!(e.hint.unwrap_or_default().contains("1024"));
            }
        }
    }

    /// Warnings of a model that was made, too.
    #[test]
    fn warnings_are_for_whoever_writes_the_recipe() {
        let w = warnings_for_the_writer(vec![
            json!("the array modifier would make 9 faces, over max_faces 5; it passed its input through (lower this modifier's count, or raise max_faces with set_limits)"),
            json!("as it is"),
        ]);
        assert_eq!(
            w,
            [
                json!("the array modifier would make 9 faces, over the limit per object 5; it passed its input through (lower this modifier's count)"),
                json!("as it is"),
            ]
        );
    }

    /// `--agent`: budgets by name, and no bytes.
    #[test]
    fn an_agent_sends_names_not_limits_or_bytes() {
        for b in [json!({"triangles": 9000}), json!(5000), json!("huge")] {
            let e = parse_for(json!({"kind":"barrel","budget":b}), true)
                .err()
                .unwrap();
            assert_eq!(
                (&e.code[..], &e.fields["field"]),
                ("recipe", &json!("budget")),
                "{b}"
            );
            let h = e.hint.unwrap_or_default();
            assert!(check::BUDGET_NAMES.iter().all(|n| h.contains(n)), "{h}");
        }
        assert!(parse(json!({"kind":"barrel","budget":{"triangles": 9000}})).is_ok());
        for b in [json!(null), json!("vehicle")] {
            assert!(parse_for(json!({"kind":"barrel","budget":b}), true).is_ok());
        }
        let run = |c: Value, agent: bool| {
            let mut r = parse_for(json!({"commands": [red("a"), c]}), agent).unwrap();
            refuse(&r).map(|_| r.commands.pop())
        };
        // Every field of bytes there is, given or not.
        let mut n = 0;
        for op in schema::OPS {
            for f in op.fields.iter().filter(|f| f.ty == "base64") {
                n += 1;
                for c in [
                    json!({"op": op.op, (f.name): "AA=="}),
                    json!({"op": op.op, "path": "x.png"}),
                ] {
                    let e = run(c.clone(), true).unwrap_err();
                    // It speaks of what was sent.
                    let sent = match c["path"].is_null() {
                        true => ("raw_data", json!(f.name)),
                        false => ("file_access", json!("path")),
                    };
                    assert_eq!(
                        (&e.code[..], &e.fields["field"]),
                        (sent.0, &sent.1),
                        "{}",
                        op.op
                    );
                    let other = if sent.0 == "raw_data" {
                        "\"path\""
                    } else {
                        "\"data\""
                    };
                    assert!(!e.message.contains(other), "{}", e.message);
                    assert_eq!(e.body["failed_index"], 1);
                    assert!(
                        e.message.contains(&format!("command 1 ({})", op.op)),
                        "{}",
                        e.message
                    );
                    followable(&for_the_writer(e, true), true, op.op);
                }
                assert!(
                    run(json!({"op": op.op, (f.name): "AA=="}), false).is_ok(),
                    "{}",
                    op.op
                );
            }
            fn deep(f: &schema::Field) -> bool {
                f.children.iter().any(|c| c.ty == "base64" || deep(c))
            }
            assert!(
                !op.fields.iter().any(deep),
                "{}: bytes inside a field",
                op.op
            );
        }
        assert!(n >= 6, "{n}");
        let e = run(
            json!({"op":"set_material","a":[{"b":"data:image/png;base64,AAAA"}]}),
            true,
        )
        .unwrap_err();
        assert_eq!(
            (&e.code[..], &e.fields["field"]),
            ("raw_data", &json!("a[0].b"))
        );
        assert!(run(json!({"op":"create_text","text":"data: base64"}), true).is_ok());
    }

    /// With `--agent` the fixes speak of budgets by name, too.
    #[test]
    fn an_agents_fixes_use_names() {
        let fix = |recipe: Value, agent: bool| {
            let mut r = parse_for(recipe, agent).unwrap();
            let mut m = assemble(&mut r).unwrap();
            assert!(
                failed(&m.reply).contains(&"triangles".to_string()),
                "{}",
                m.reply
            );
            fixes(&r, &mut m, &no_hurry());
            fix(&m, "triangles")
        };
        for agent in [false, true] {
            let says = fix(json!({"kind":"dog","budget":"prop"}), agent);
            assert!(says.contains("leave \"budget\" out"), "{says}");
            assert_eq!(says.contains("raise its"), !agent, "{says}");
            let (_, recipe) = says
                .split_once("as commands: ")
                .unwrap_or_else(|| panic!("no recipe in: {says}"));
            let recipe: Value = serde_json::from_str(recipe).unwrap();
            assert_eq!(recipe["budget"], "prop");
            let mut r = parse_for(recipe, agent).unwrap();
            let m = assemble(&mut r).unwrap();
            assert!(!failed(&m.reply).contains(&"triangles".to_string()));
        }
        let says = fix(json!({"kind":"car","budget":"prop"}), true);
        assert!(!says.contains("raise \"budget\""), "{says}");
        assert!(says.contains("set \"budget\" to \"vehicle\""), "{says}");
    }

    /// A field is left out of the search only if it cannot help: no value
    /// of it makes the model cheaper.
    #[test]
    fn only_fields_that_can_help_are_tried() {
        let goal = |id: &str| vec![id.to_string()];
        let tried = |c: &Value, id: &str| {
            let n = std::cell::Cell::new(0);
            let fix = field_fix(c, &goal(id), &|_| {
                n.set(n.get() + 1);
                false
            });
            assert_eq!(fix, None);
            n.get()
        };
        for c in [
            json!({"op":"vehicle","style":"car"}),
            json!({"op":"asset","kind":"boat"}),
            json!({"op":"asset","kind":"lantern"}),
            json!({"op":"asset","kind":"boat","center":[0,3,0]}),
        ] {
            assert_eq!(tried(&c, "triangles"), 0, "{c}");
        }
        assert_eq!(
            tried(&json!({"op":"vehicle","spoiler":true}), "triangles"),
            1
        );
        assert!(
            tried(
                &json!({"op":"asset","kind":"boat","center":[0,3,0]}),
                "ground"
            ) > 0
        );
        assert!(tried(&json!({"op":"asset","kind":"barrel"}), "triangles") >= 2);

        // Triangles and bytes of what a command makes.
        let cost = |c: &Value| -> Option<(u64, usize)> {
            let mut s = Session::new();
            let ok = run::apply_reply(&mut s, c).unwrap()["ok"] == json!(true);
            ok.then(|| (triangles(&s), run::export_glb(&mut s).unwrap().0.len()))
        };
        let assets = AssetKind::ALL
            .iter()
            .map(|k| json!({"op":"asset","kind":k.name()}));
        let mut left_out = 0;
        for c in assets.chain([json!({"op":"vehicle"})]) {
            let was = cost(&c).unwrap();
            let spec = schema::op_spec(c["op"].as_str().unwrap()).unwrap();
            for f in spec
                .fields
                .iter()
                .filter(|f| ["bool", "int"].contains(&f.ty))
            {
                let skipped = |id: &str| !can_help(&c, f, &goal(id));
                let (triangles, bytes) = (skipped("triangles"), skipped("file_size"));
                if ["seed", "far"].contains(&f.name) || !(triangles || bytes) {
                    continue;
                }
                let least = f.range.and_then(|r| r.min).map(|m| json!(m as u64));
                let mut with = c.clone();
                with[f.name] = least.unwrap_or(json!(f.default != Some("true")));
                // None: the kind does not take the field.
                if let Some(now) = cost(&with) {
                    left_out += 1;
                    let cheaper = (triangles && now.0 < was.0) || (bytes && now.1 < was.1);
                    assert!(!cheaper, "{with}: {was:?} -> {now:?}");
                }
            }
        }
        assert!(left_out >= 5, "{left_out}");
    }

    /// The same for every check of what a model costs, on the finished
    /// models: no switch, count or choice that is not tried would have
    /// helped, whether the kind has its images or not.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "slow without optimization")]
    fn no_field_left_out_would_have_helped() {
        const ALL: [&str; 5] = [
            "triangles",
            "file_size",
            "texture_size",
            "material_count",
            "far_triangles",
        ];
        // By check: what the model has, over what it may have.
        let costs = |c: &Value| -> Option<Vec<f64>> {
            let mut r = parse(json!({"commands": [c]})).ok()?;
            // As a kind, so that it has its own far version.
            r.kind = true;
            let m = assemble(&mut r).ok()?;
            let n = |id: &str, k: &str| check_of(&m.reply, id)[k].as_f64();
            Some(
                ALL.map(|id| n(id, "value").unwrap_or(0.0) / n(id, "limit").unwrap_or(1.0))
                    .to_vec(),
            )
        };
        let assets = AssetKind::ALL.iter().flat_map(|k| {
            [true, false].map(|t| json!({"op":"asset","kind":k.name(),"textures":t}))
        });
        let others = [json!({"op":"vehicle"}), json!({"op":"animal"})];
        let mut cases = Vec::new();
        for c in assets.chain(others) {
            let spec = schema::op_spec(c["op"].as_str().unwrap()).unwrap();
            for f in spec.fields {
                let ids: Vec<usize> = (0..ALL.len())
                    .filter(|&i| !can_help(&c, f, &[ALL[i].to_string()]))
                    .collect();
                // These make another model, not this one cheaper.
                if ids.is_empty() || ["seed", "kind", "species", "style", "far"].contains(&f.name) {
                    continue;
                }
                let least = f.range.and_then(|r| r.min).map(|m| json!(m as u64));
                let values: Vec<Value> = match f.ty {
                    "int" => least.into_iter().collect(),
                    "bool" => {
                        let on = c[f.name].as_bool().unwrap_or(f.default == Some("true"));
                        vec![json!(!on)]
                    }
                    _ => f.enum_values.iter().map(|v| json!(v)).collect(),
                };
                for v in values {
                    let mut with = c.clone();
                    with[f.name] = v;
                    cases.push((c.clone(), with, ids.clone()));
                }
            }
        }
        let n = std::sync::atomic::AtomicUsize::new(0);
        all_pass(&cases, |(c, with, ids), bad| {
            // None: the kind does not take the field.
            let Some(now) = costs(with) else { return };
            n.fetch_add(1, Ordering::SeqCst);
            let was = costs(c).unwrap();
            for &i in ids {
                // Left out on purpose, see `can_help`.
                let ears = ALL[i] == "file_size" && with["ear_shape"].is_string();
                let least = if ears { was[i] * 0.97 } else { was[i] };
                if now[i] < least {
                    bad.push(format!("{with}: {} {} -> {}", ALL[i], was[i], now[i]));
                }
            }
        });
        let n = n.into_inner();
        println!("{n} of {} cases", cases.len());
        assert!(n >= 40, "{n}");
    }

    #[test]
    fn a_panic_is_an_error() {
        let e = no_panic(|| -> CliResult<()> { panic!("oh no") }).unwrap_err();
        assert_eq!((e.exit.code(), &e.code[..]), (1, "internal"));
        assert!(
            e.message.contains("oh no") && e.hint.is_some(),
            "{}",
            e.message
        );
    }

    #[test]
    fn a_failed_write_changes_nothing() {
        let d = std::env::temp_dir().join(format!("meshforge-write-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let one = |t: &str| {
            [
                (d.join("in/a"), t.as_bytes().to_vec()),
                (d.join("in/b"), t.as_bytes().to_vec()),
            ]
        };
        let dir = d.join("in");
        write_all(&dir, &one("old")).unwrap();
        write_all(&dir, &one("new")).unwrap();
        assert_eq!(std::fs::read(dir.join("a")).unwrap(), b"new");
        // The second file cannot be put in place: the first is put back.
        let mut bad = one("newer").to_vec();
        bad[1].0 = dir.join("no/b");
        assert!(write_all(&dir, &bad).is_err());
        std::fs::remove_file(dir.join("b")).unwrap();
        std::fs::create_dir(dir.join("b")).unwrap();
        assert!(write_all(&dir, &one("newer")).is_err());
        assert_eq!(std::fs::read(dir.join("a")).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        // Folders made for nothing go again.
        let deep = d.join("x/y");
        assert!(write_all(&deep, &[(deep.join("no/c"), vec![1])]).is_err());
        assert!(!d.join("x").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Too costly at an extreme, and nothing else: (kind, change, checks).
    const COSTLY: &[(&str, &str, &[&str])] = &[
        ("fence", "panels 32", &["triangles"]),
        ("potion_bottle", "segments 128", &["triangles"]),
        ("shield", "segments 128", &["triangles"]),
        // Stretched to cubes of 1 or 10 km: simplified, it loses its shape.
        ("tree", "size 1000", &["far_triangles"]),
        ("tree", "size 10000", &["far_triangles"]),
    ];

    /// Values the kind itself refuses: (kind, change). Fields it does not
    /// take at all are not listed.
    const SKIPPED: &[(&str, &str)] = &[
        ("shield", "shape \"cone\""),
        ("shield", "shape \"palm\""),
        ("shield", "shape \"pine\""),
        ("stool", "shape \"cone\""),
        ("stool", "shape \"heater\""),
        ("stool", "shape \"palm\""),
        ("stool", "shape \"pine\""),
        ("table", "shape \"cone\""),
        ("table", "shape \"heater\""),
        ("table", "shape \"palm\""),
        ("table", "shape \"pine\""),
        ("tree", "shape \"heater\""),
        ("tree", "shape \"rect\""),
    ];

    /// The values to try for `asset`'s field `f`: both ends and halfway, every
    /// name, both ways of a switch (`height`: the default asset's).
    fn ends(f: &schema::Field, height: f64) -> Vec<Value> {
        match (f.name, f.range) {
            ("kind" | "name" | "size" | "center" | "far", _) => vec![],
            ("rotate_deg", _) => vec![json!(-37), json!(180)],
            // Its range is a share of the height.
            ("seat_height", _) => vec![json!(0.151 * height), json!(0.849 * height)],
            (_, Some(r)) => {
                let (lo, hi) = (r.min.unwrap(), r.max.unwrap());
                if f.ty == "int" {
                    vec![
                        json!(lo as u64),
                        json!((lo + hi) as u64 / 2),
                        json!(hi as u64),
                    ]
                } else {
                    vec![json!(lo), json!(0.5 * (lo + hi)), json!(hi)]
                }
            }
            _ if f.ty == "bool" => vec![json!(false), json!(true)],
            _ if !f.enum_values.is_empty() => f.enum_values.iter().map(|v| json!(v)).collect(),
            _ => panic!("asset.{}: say here which values to try", f.name),
        }
    }

    /// Runs `one` on every case, in parallel; panics with all it returns.
    fn all_pass<T: Sync>(cases: &[T], one: impl Fn(&T, &mut Vec<String>) + Sync) {
        let next = std::sync::atomic::AtomicUsize::new(0);
        let work = || {
            let mut out = Vec::new();
            while let Some(c) = cases.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                one(c, &mut out);
            }
            out
        };
        let threads = std::thread::available_parallelism()
            .map_or(2, usize::from)
            .min(8);
        let mut bad: Vec<String> = std::thread::scope(|s| {
            let t: Vec<_> = (0..threads).map(|_| s.spawn(work)).collect();
            t.into_iter().flat_map(|t| t.join().unwrap()).collect()
        });
        bad.sort();
        assert!(
            bad.is_empty(),
            "{} of {} cases:\n{}",
            bad.len(),
            cases.len(),
            bad.join("\n")
        );
    }

    /// Every kind with every pair of its fields, each at both ends and
    /// halfway: every check passes but triangles, file size and the far
    /// version's triangles, which only the kinds here may miss, with a fix
    /// that names the field to lower.
    #[test]
    fn every_kind_passes_with_every_pair_of_fields() {
        const MAY_COST: &[&str] = &["barrel", "fence", "house", "potion_bottle", "shield"];
        let spec = schema::op_spec("asset").unwrap();
        let mut cases: Vec<(&str, Value)> = Vec::new();
        for kind in meshforge::ops::AssetKind::ALL {
            let height = (f64::from(kind.default_size()[1]) * 1e4).round() / 1e4;
            let fields: Vec<_> = kind
                .fields()
                .iter()
                .map(|n| spec.fields.iter().find(|f| f.name == *n).unwrap())
                .collect();
            for (i, a) in fields.iter().enumerate() {
                // And flat, which builds other leaves.
                for x in ends(a, height) {
                    let mut r = json!({"kind": kind.name(), "textures": false});
                    r[a.name] = x;
                    cases.push((kind.name(), r));
                }
                for b in &fields[i + 1..] {
                    for x in ends(a, height) {
                        for y in ends(b, height) {
                            let mut r = json!({"kind": kind.name()});
                            r[a.name] = x.clone();
                            r[b.name] = y;
                            cases.push((kind.name(), r));
                        }
                    }
                }
            }
        }
        assert!(cases.len() > 300, "{}", cases.len());
        all_pass(&cases, |(kind, recipe), out| {
            let mut r = parse(recipe.clone()).unwrap();
            let mut m = match assemble(&mut r) {
                Ok(m) => m,
                // Another kind's shape, or two that exclude each other.
                Err(e) => {
                    let field = e.fields.get("field").and_then(Value::as_str);
                    if !field.is_some_and(|f| recipe.get(f).is_some()) {
                        out.push(format!("{recipe}: {}", e.message));
                    }
                    return;
                }
            };
            let f = failed(&m.reply);
            if f.is_empty() {
                return;
            }
            fixes(&r, &mut m, &no_hurry());
            for id in &f {
                let cost = ["triangles", "file_size", "far_triangles"].contains(&id.as_str());
                let fix = fix(&m, id);
                if !(cost
                    && MAY_COST.contains(kind)
                    && (fix.starts_with("lower \"") || fix.starts_with("set \"")))
                {
                    out.push(format!("{recipe}: {id}: {fix}"));
                }
            }
        });
    }

    /// Every kind, as it comes and with each field at both ends and halfway, passes
    /// every check; only the cost may fail, where COSTLY says so.
    #[test]
    fn every_kind_passes_with_every_field() {
        let spec = schema::op_spec("asset").unwrap();
        let field = |n: &str| spec.fields.iter().find(|f| f.name == n).unwrap();
        let mut cases: Vec<(&str, String, Value)> = Vec::new();
        for &kind in field("kind").enum_values {
            let mut add = |what: String, k: &str, v: Value| {
                let mut r = json!({"kind": kind});
                r[k] = v;
                cases.push((kind, what, r));
            };
            add("default".into(), "name", json!(kind));
            let mut one = Session::new();
            run::apply_reply(&mut one, &json!({"op":"asset","kind":kind})).unwrap();
            let b = one.objects()[0].mesh.bounding_box().unwrap();
            let size = b.size().map(f64::from);
            for f in spec.fields {
                for v in ends(f, size[1]) {
                    add(format!("{} {v}", f.name), f.name, v);
                }
            }
            for k in 0..3 {
                for by in [0.5, 2.0] {
                    let mut v = size;
                    v[k] *= by;
                    add(
                        format!("size {} x{by}", ["x", "y", "z"][k]),
                        "size",
                        json!(v),
                    );
                }
            }
            for v in [0.01, 0.1, 1.0, 10.0, 100.0, 1000.0, 10000.0] {
                add(format!("size {v}"), "size", json!([v, v, v]));
            }
        }
        all_pass(&cases, |(kind, what, recipe), out| {
            let mut r = parse(recipe.clone()).unwrap();
            match assemble(&mut r) {
                Ok(mut m) => {
                    let f = failed(&m.reply);
                    let cost = COSTLY.iter().find(|c| (c.0, c.1) == (*kind, what));
                    if cost.map_or(&[][..], |c| c.2) != f {
                        let why: Vec<String> = f.iter().map(|id| fix(&m, id)).collect();
                        let why = why.join(" | ").chars().take(300).collect::<String>();
                        out.push(format!("{kind}, {what}: {f:?} {why}"));
                    }
                    // The fix names a field and a value that passes, or
                    // says that none was found (for a size alone).
                    if cost.is_some() {
                        fixes(&r, &mut m, &no_hurry());
                        for id in &f {
                            let fix = fix(&m, id);
                            let ok = (fix.starts_with("lower \"") || fix.starts_with("set \""))
                                && made(follow(recipe, &fix))
                                    .is_ok_and(|x| failed(&x.1.reply).is_empty());
                            let none = what.starts_with("size") && fix.contains("No single field");
                            if !ok && !none {
                                out.push(format!("{kind}, {what}: bad fix for {id}: {fix}"));
                            }
                        }
                    }
                }
                Err(e) => {
                    let field = what.split(' ').next().unwrap();
                    let own = AssetKind::ALL
                        .iter()
                        .find(|k| k.name() == *kind)
                        .is_some_and(|k| k.fields().contains(&field));
                    let common = ["size", "default", "rotate_deg"].contains(&field);
                    if (own || common) && !SKIPPED.contains(&(kind, what)) {
                        out.push(format!("{kind}, {what}: not made: {}", e.message));
                    }
                }
            }
        });
    }

    /// `glb` without shine and bumps, whose glints come and go with a turn.
    fn matte(glb: &[u8]) -> Vec<u8> {
        let n = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let mut j: Value = serde_json::from_slice(&glb[20..20 + n]).unwrap();
        for m in j["materials"].as_array_mut().unwrap() {
            let m = m.as_object_mut().unwrap();
            m.remove("normalTexture");
            let p = m.entry("pbrMetallicRoughness").or_insert(json!({}));
            let p = p.as_object_mut().unwrap();
            p.remove("metallicRoughnessTexture");
            p.insert("metallicFactor".into(), json!(0));
            p.insert("roughnessFactor".into(), json!(1));
        }
        let mut text = j.to_string().into_bytes();
        text.resize(text.len().next_multiple_of(4), b' ');
        let mut out = glb[..8].to_vec();
        let size = 20 + text.len() + glb.len() - 20 - n;
        out.extend((size as u32).to_le_bytes());
        out.extend((text.len() as u32).to_le_bytes());
        out.extend(&glb[16..20]);
        out.extend(text);
        out.extend(&glb[20 + n..]);
        out
    }

    /// The model from eight sides, small, as a far version is seen.
    fn shots(glb: &[u8]) -> Vec<Vec<[f32; 3]>> {
        let opts = RenderOptions {
            size: FAR_PIXELS as u32,
            views: vec![View::ThreeQuarter],
            labels: false,
            style: Style::Beauty,
            ..RenderOptions::default_preview()
        };
        let mut s = import(&matte(glb), "m").unwrap();
        let all: Vec<String> = s.objects().iter().map(|o| o.name.clone()).collect();
        // What has a parent turns with it.
        let top = |n: &&String| {
            s.object(n)
                .unwrap()
                .node()
                .is_none_or(|n| n.parent.is_none())
        };
        let top: Vec<String> = all.iter().filter(top).cloned().collect();
        (0..8)
            .map(|_| {
                for o in &top {
                    let turn = json!({"op":"transform","object":o,"target":"object","rotate_deg":[0,45,0],"pivot":"origin"});
                    assert_eq!(run::apply_reply(&mut s, &turn).unwrap()["ok"], json!(true));
                }
                let png = render_session(&s, &all, &opts).unwrap();
                let (_, _, texels) = decode_image(&png.bytes).unwrap();
                texels
                    .iter()
                    .map(|t| [0, 1, 2].map(|k| f32::from(t[k])))
                    .collect()
            })
            .collect()
    }

    const FAR_PIXELS: usize = 64;
    /// Side of a cell whose mean colours are compared, pixels.
    const FAR_CELL: usize = 4;

    /// How far `b` looks from `a`, the worst of the sides: the pixels of
    /// either outline more than one pixel from the other's, as a share of
    /// `a`'s, and the most a cell's mean colour differs (of 255).
    fn look_apart(a: &[Vec<[f32; 3]>], b: &[Vec<[f32; 3]>]) -> (f32, f32) {
        let apart = |p: [f32; 3], q: [f32; 3]| {
            ((0..3).map(|k| (p[k] - q[k]).powi(2)).sum::<f32>() / 3.0).sqrt()
        };
        let (mut outline, mut colour) = (0.0f32, 0.0f32);
        for (a, b) in a.iter().zip(b) {
            let ground = a[0];
            let on = |p: &[f32; 3]| apart(*p, ground) > 2.0;
            let area = a.iter().filter(|p| on(p)).count();
            // The pixels of `s` with none of `t` on them or next to them.
            let alone = |s: &[[f32; 3]], t: &[[f32; 3]]| {
                let near = |i: usize| {
                    let (x, y) = (i % FAR_PIXELS, i / FAR_PIXELS);
                    let around = |c: usize| c.saturating_sub(1)..(c + 2).min(FAR_PIXELS);
                    around(y).any(|y| around(x).any(|x| on(&t[y * FAR_PIXELS + x])))
                };
                (0..s.len()).filter(|&i| on(&s[i]) && !near(i)).count()
            };
            outline = outline.max((alone(a, b) + alone(b, a)) as f32 / area as f32);
            let cells = FAR_PIXELS / FAR_CELL;
            let mean = |s: &[[f32; 3]], x: usize, y: usize| {
                let mut m = [0.0f32; 3];
                for i in 0..FAR_CELL * FAR_CELL {
                    let (px, py) = (x * FAR_CELL + i % FAR_CELL, y * FAR_CELL + i / FAR_CELL);
                    let p = s[py * FAR_PIXELS + px];
                    m = [0, 1, 2].map(|k| m[k] + p[k] / (FAR_CELL * FAR_CELL) as f32);
                }
                m
            };
            for c in 0..cells * cells {
                let (x, y) = (c % cells, c / cells);
                colour = colour.max(apart(mean(a, x, y), mean(b, x, y)));
            }
        }
        (outline, colour)
    }

    /// Most that a far version may look apart ([`look_apart`]). Simplified
    /// instead of built, five kinds visibly break and are 34 to 132 apart in
    /// colour, and the palm's outline 0.17; whole far versions are up to 30
    /// and 0.012 apart.
    const FAR_LOOK: (f32, f32) = (0.03, 31.0);

    /// Seen small from eight sides, every far version looks like its model.
    #[test]
    fn far_versions_look_like_their_models() {
        let mut cases: Vec<Value> = AssetKind::ALL
            .iter()
            .map(|k| json!({"kind": k.name()}))
            .collect();
        cases.extend([
            json!({"kind":"barrel","hoops":8}),
            json!({"kind":"bridge","rails":false}),
            json!({"kind":"fence","pickets":8}),
            json!({"kind":"tree","shape":"palm"}),
            json!({"kind":"chair","arms":true}),
            json!({"kind":"crate","size":[1,1,1]}),
            json!({"kind":"fence","panels":16}),
            json!({"kind":"house","roof":"hip","floors":2}),
            json!({"kind":"house","roof":"flat","windows":6}),
            json!({"kind":"shield","shape":"heater"}),
            json!({"kind":"table","shape":"round"}),
            json!({"kind":"treasure_chest","open":100}),
            json!({"kind":"vehicle"}),
            json!({"kind":"vehicle","roof_rack":true,"spoiler":true,"spare_wheel":true}),
        ]);
        cases.extend(STYLES.map(|s| json!({"kind":"car","style":s})));
        all_pass(&cases, |recipe, out| {
            let (_, m) = made(recipe.clone()).unwrap();
            let (outline, colour) = look_apart(&shots(&m.glb), &shots(&m.far_glb));
            println!("{recipe}: outline {outline:.3}, colour {colour:.1}");
            if outline > FAR_LOOK.0 || colour > FAR_LOOK.1 {
                out.push(format!(
                    "{recipe}: outline {outline:.3}, colour {colour:.1}"
                ));
            }
        });
        // And the test sees what it is for: these far versions are broken.
        for kind in ["house", "crate", "barrel", "treasure_chest", "well"] {
            let (r, m) = made(json!({ "kind": kind })).unwrap();
            let far = far_version(&m.glb, None, kind, &r.budget, &Near::default())
                .unwrap()
                .0;
            let (outline, colour) = look_apart(&shots(&m.glb), &shots(&far));
            println!("{kind}, simplified: outline {outline:.3}, colour {colour:.1}");
            assert!(colour > FAR_LOOK.1, "{kind}: {outline:.3} {colour:.1}");
        }
        // The palm loses its fronds: the outline tells.
        let (r, m) = made(json!({"kind":"tree","shape":"palm","name":"palm"})).unwrap();
        let far = far_version(&m.glb, None, "palm", &r.budget, &Near::default())
            .unwrap()
            .0;
        let (outline, colour) = look_apart(&shots(&m.glb), &shots(&far));
        println!("palm, simplified: outline {outline:.3}, colour {colour:.1}");
        assert!(outline > FAR_LOOK.0, "palm: {outline:.3} {colour:.1}");
    }

    /// A file `make` wrote passes `meshforge check` too, whose tolerance for a
    /// gap is a third of what `make` allows in a far version.
    #[test]
    fn far_versions_pass_check() {
        let mut cases: Vec<Value> = AssetKind::ALL
            .iter()
            .map(|k| json!({"kind": k.name()}))
            .collect();
        for size in [
            [0.6, 0.36, 0.2],
            [0.2, 0.36, 0.6],
            [0.1, 0.9, 0.1],
            [0.5, 0.15, 0.5],
            [2.0, 3.6, 2.0],
        ] {
            cases.push(json!({"kind":"lantern","size":size}));
        }
        all_pass(&cases, |recipe, out| {
            let (r, m) = made(recipe.clone()).unwrap();
            let len = m.far_glb.len() as u64;
            let e = check::examine(&m.far_glb, len, "far", &r.budget, None).unwrap();
            for id in failed(&e.reply) {
                out.push(format!("{recipe}: {id}: {}", words_of(&e.reply, &id)));
            }
        });
    }

    /// (lowest y, signed volume times six) of a model.
    fn lowest_and_volume(glb: &[u8]) -> (f32, f64) {
        let s = import(glb, "m").unwrap();
        let (mut low, mut volume) = (f32::MAX, 0.0);
        for o in s.objects() {
            low = low.min(o.mesh.bounding_box().unwrap().min[1]);
            for t in o.mesh.triangulate() {
                let [a, b, c] = t.map(|h| o.mesh.position(o.mesh.from_vertex(h)).map(f64::from));
                volume += a[0] * (b[1] * c[2] - b[2] * c[1])
                    + a[1] * (b[2] * c[0] - b[0] * c[2])
                    + a[2] * (b[0] * c[1] - b[1] * c[0]);
            }
        }
        (low, volume)
    }

    /// What the model has too is not repaired in its far version.
    #[test]
    fn a_far_version_keeps_what_the_model_has() {
        // A room seen from inside, few and many triangles.
        for levels in [1, 4] {
            let room = json!({"commands":[
                {"op":"create_primitive","kind":"cube","name":"sky","size":10,"center":[0,5,0]},
                {"op":"subdivide","object":"sky","levels":levels},
                {"op":"flip_normals","object":"sky"},
                {"op":"set_material","object":"sky","name":"blue","color":[0.2,0.4,0.9]}]});
            let (_, m) = made(room).unwrap();
            assert!(failed(&m.reply).contains(&"inside_out".to_string()));
            let (near, far) = (lowest_and_volume(&m.glb).1, lowest_and_volume(&m.far_glb).1);
            assert!(near < -100.0 && far < -100.0, "{near} {far}");
        }
        // Hung 1.5 cm up on purpose.
        let (_, m) = made(json!({"kind":"lantern","center":[0,0.015,0]})).unwrap();
        assert!(failed(&m.reply).contains(&"ground".to_string()));
        let (near, far) = (lowest_and_volume(&m.glb).0, lowest_and_volume(&m.far_glb).0);
        assert!((near - 0.015).abs() < 1e-4, "{near}");
        assert!((far - near).abs() < 1e-3, "{near} {far}");
    }

    fn glb_of(commands: Value) -> Vec<u8> {
        let mut s = Session::new();
        let r = run::apply_reply(&mut s, &commands).unwrap();
        assert_eq!(r["ok"], true, "{r}");
        run::export_glb(&mut s).unwrap().0
    }

    /// One part is turned round; the cavity in the same object stays.
    #[test]
    fn a_far_repair_turns_only_the_broken_part() {
        let glb = glb_of(json!([
            block("a", json!(2), json!([0, 1, 0])),
            block("hollow", json!(1), json!([0, 1, 0])),
            {"op":"flip_normals","object":"hollow"},
            block("chip", json!(0.5), json!([1.25, 0.25, 0])),
            {"op":"flip_normals","object":"chip"},
            {"op":"join","objects":["a","hollow","chip"]},
        ]));
        let budget = check::Budget::named("prop").unwrap();
        let (broken, repairs) = check::broken_shape(&glb, "a", &budget, &Near::default()).unwrap();
        let ids: Vec<&str> = broken.iter().map(|b| b.0.as_str()).collect();
        assert!(ids.contains(&"inside_out"), "{broken:?}");
        let mut s = import(&glb, "a").unwrap();
        for c in &repairs {
            assert_eq!(run::apply_reply(&mut s, c).unwrap()["ok"], true, "{c}");
        }
        let (_, v) = lowest_and_volume(&run::export_glb(&mut s).unwrap().0);
        assert!((v / 6.0 - (8.0 - 1.0 + 0.125)).abs() < 1e-3, "{}", v / 6.0);
        // The model has it too: not reported, not repaired.
        let near = Near {
            fails: vec!["inside_out".into()],
            cavities: vec![],
        };
        let (broken, repairs) = check::broken_shape(&glb, "a", &budget, &near).unwrap();
        assert!(!broken.iter().any(|b| b.0 == "inside_out"), "{broken:?}");
        assert!(repairs.is_empty(), "{repairs:?}");
        // The model's cavity, now sticking out of its shell, is not turned.
        let hollow = |x: f64, chip: bool| {
            let mut c = vec![
                block("a", json!(2), json!([0, 1, 0])),
                block("hollow", json!(1), json!([x, 1, 0])),
                json!({"op":"flip_normals","object":"hollow"}),
                block("chip", json!(0.5), json!([1.25, 0.25, 0])),
            ];
            if chip {
                c.push(json!({"op":"flip_normals","object":"chip"}));
            }
            c.push(json!({"op":"join","objects":["a","hollow","chip"]}));
            glb_of(json!(c))
        };
        let near = hollow(0.45, false);
        let near = check::examine(&near, 0, "a", &budget, None).unwrap();
        assert_eq!(near.cavities.len(), 1);
        let near = Near {
            fails: failed(&near.reply),
            cavities: near.cavities,
        };
        let glb = hollow(0.55, true);
        let (_, repairs) = check::broken_shape(&glb, "a", &budget, &near).unwrap();
        assert_eq!(repairs.len(), 1, "{repairs:?}");
        assert_eq!(repairs[0]["faces"].as_array().unwrap().len(), 12);
    }

    /// A repair moves nothing by more than 2% of the model's size, however
    /// small it is.
    #[test]
    fn a_far_repair_moves_a_small_model_little() {
        let budget = check::Budget::named("prop").unwrap();
        for (size, moved) in [(1.0, true), (0.1, false)] {
            // 1 cm above the ground.
            let glb = glb_of(json!([block(
                "a",
                json!(size),
                json!([0, 0.5 * size + 0.01, 0])
            )]));
            let (broken, repairs) =
                check::broken_shape(&glb, "a", &budget, &Near::default()).unwrap();
            assert!(broken.iter().any(|b| b.0 == "ground"), "{size}: {broken:?}");
            assert_eq!(!repairs.is_empty(), moved, "{size}: {repairs:?}");
        }
    }

    /// When the built far version cannot be read or simplified, the model is.
    #[test]
    fn a_failed_built_far_version_is_replaced() {
        let (r, m) = made(json!({"kind":"stool"})).unwrap();
        let (_, far) = far_version(
            &m.glb,
            Some(b"no glb"),
            "stool",
            &r.budget,
            &Near::default(),
        )
        .unwrap();
        assert!(far.triangles > 0 && far.triangles <= far.target);
    }

    /// The commands a fix says to run.
    fn run_of(fix: &str) -> Vec<Value> {
        let (_, run) = fix.split_once(" Run {").unwrap_or_else(|| panic!("{fix}"));
        let run = format!("{{{run}").replace("} then {", "}\n{");
        run.lines()
            .map(|c| serde_json::from_str(c).unwrap_or_else(|e| panic!("{e}: {fix}")))
            .collect()
    }

    fn block(n: &str, size: Value, center: Value) -> Value {
        json!({"op":"create_primitive","kind":"cube","name":n,"size":size,"center":center})
    }

    fn red(n: &str) -> Value {
        json!({"op":"set_material","object":n,"name":"red","color":[1,0,0]})
    }

    /// Each triangle's corners, position and UV, sorted.
    fn corners(m: &Made) -> Vec<Vec<[i64; 5]>> {
        let mesh = &m.session.objects()[0].mesh;
        let uv = crate::render::material::corner_uvs(mesh, 0).unwrap();
        let mm = |x: f32| (f64::from(x) * 1e3).round() as i64;
        let mut all: Vec<Vec<[i64; 5]>> = mesh
            .faces()
            .map(|f| {
                let mut c: Vec<[i64; 5]> = mesh
                    .face_halfedges(f)
                    .map(|h| {
                        let (p, t) = (mesh.position(mesh.from_vertex(h)), uv[h.index()]);
                        [mm(p[0]), mm(p[1]), mm(p[2]), mm(t[0]), mm(t[1])]
                    })
                    .collect();
                c.sort_unstable();
                c
            })
            .collect();
        all.sort();
        all
    }

    /// A textured kind over a tight budget: a fix that can be followed works
    /// and never unwraps; one made of commands keeps every image.
    #[test]
    fn a_textured_kinds_fix_keeps_its_images() {
        let cases: Vec<(&str, &str)> = AssetKind::ALL
            .iter()
            .flat_map(|k| [(k.name(), "triangles"), (k.name(), "bytes")])
            .collect();
        all_pass(&cases, |(kind, what), out| {
            let images = |m: &Made| {
                m.glb
                    .windows(8)
                    .filter(|w| w == b"\x89PNG\r\n\x1a\n")
                    .count()
            };
            let (_, m) = made(json!({ "kind": kind })).unwrap();
            assert!(images(&m) > 0, "{kind}");
            let tight = m.reply[*what].as_u64().unwrap() * 7 / 10;
            let mut recipe = json!({"kind": kind, "budget": {}});
            recipe["budget"][*what] = json!(tight);
            let (_, m) = made(recipe.clone()).unwrap();
            for id in failed(&m.reply) {
                let f = fix(&m, &id);
                if f.contains("uv_unwrap") {
                    out.push(format!("{kind} {what}: unwraps: {f}"));
                }
                let field = f.starts_with("lower \"") || f.starts_with("set \"");
                if !field && !f.contains("{\"") {
                    continue;
                }
                let next = made(follow(&recipe, &f));
                if !next.is_ok_and(|n| {
                    !failed(&n.1.reply).contains(&id)
                        && !failed(&n.1.reply).contains(&"uvs".to_string())
                        && (field || images(&n.1) == images(&m))
                }) {
                    out.push(format!("{kind} {what}: {id}: does not work: {f}"));
                }
            }
        });
    }

    /// Closing a hole in a textured box leaves the image where it was on
    /// every other face; a fix never unwraps an object an image is on.
    #[test]
    fn a_fix_keeps_the_image_in_place() {
        let wood = json!({"op":"generate_texture","preset":"wood","size":64,"object":"a","name":"wood","uv_scale":[4,4]});
        let hole = [
            json!({"op":"select","object":"a","select":{"faces_facing":[0,-1,0]}}),
            json!({"op":"delete_faces","object":"a"}),
        ];
        let ball = json!({"op":"create_primitive","kind":"uv_sphere","name":"a","radius":0.5,"segments":32,"rings":16,"center":[0,0.5,0]});
        let cube = block("a", json!([6, 3, 4]), json!([0, 1.5, 0]));
        let one = json!({"op":"delete_faces","object":"a","faces":[200]});
        // The ball's new face lies well among the UVs around it. The box's
        // bottom would be squashed to a line: words.
        for (c, easy) in [
            (vec![ball, wood.clone(), one], true),
            ([&[cube, wood][..], &hole].concat(), false),
        ] {
            let (r, m) = made(json!({ "commands": c })).unwrap();
            assert_eq!(failed(&m.reply), ["open_surfaces"]);
            let f = fix(&m, "open_surfaces");
            assert!(!f.contains("uv_unwrap"), "{f}");
            assert_eq!(f.contains(" Run {"), easy, "{f}");
            let fill = vec![json!({"op":"fill","object":"a"})];
            let run = if easy { run_of(&f) } else { fill.clone() };
            assert_eq!(run, fill);
            let all = [&r.commands[..], &run].concat();
            let (_, after) = made(json!({ "commands": all })).unwrap();
            let (old, new) = (corners(&m), corners(&after));
            assert_eq!(old.len() + 1, new.len());
            assert!(old.iter().all(|f| new.contains(f)), "{old:?}\n{new:?}");
            if easy {
                assert!(after.reply["ok"] == json!(true), "{}", after.reply);
            } else {
                // Squashed UVs under an image: words too.
                assert_eq!(failed(&after.reply), ["uvs"]);
                let f = fix(&after, "uvs");
                assert!(f.contains("an image is on it") && !f.contains('{'), "{f}");
            }
        }
    }

    /// 600 boxes over the budget: `decimate` would make wedges of them.
    #[test]
    fn boxes_are_not_simplified_into_wedges() {
        let grid = |n: u64, m: u64| json!({"op":"array","object":"a","count":n,"offset":[0.5,0,0],"count2":m,"offset2":[0,0,0.5]});
        let boxes = [
            block("a", json!(0.4), json!([0, 0.2, 0])),
            red("a"),
            grid(25, 24),
        ];
        let (_, m) = made(json!({ "commands": boxes })).unwrap();
        assert!(failed(&m.reply).contains(&"triangles".to_string()));
        let f = fix(&m, "triangles");
        assert!(!f.contains("Run {") && !f.contains("\"op\""), "{f}");
        assert!(f.contains("7200 triangles in 600 separate"), "{f}");
        // The same as a kind: a field or words, never decimate.
        let (_, m) = made(json!({"kind":"fence","panels":32,"pickets":16})).unwrap();
        assert!(!fix(&m, "triangles").contains("decimate\""));
        // Round things with triangles to spare still get it.
        for (name, seg, rings, n) in [("ball", 80, 60, 1), ("balls", 32, 24, 4)] {
            let ball = json!({"op":"create_primitive","kind":"uv_sphere","name":"a","radius":0.2,"segments":seg,"rings":rings,"center":[0,0.2,0]});
            let (_, m) = made(json!({"commands": [ball, red("a"), grid(n, 1)]})).unwrap();
            let f = fix(&m, "triangles");
            assert_eq!(run_of(&f)[0]["op"], "decimate", "{name}: {f}");
        }
    }

    #[test]
    fn a_long_fix_is_words_with_a_count() {
        for (n, words) in [(12, false), (13, true)] {
            let mut c = Vec::new();
            for i in 0..n {
                let name = format!("b{i}");
                c.push(block(&name, json!(0.5), json!([i, 1, 0])));
                c.push(red(&name));
            }
            let (_, m) = made(json!({ "commands": c })).unwrap();
            let f = fix(&m, "ground");
            if words {
                assert!(f.contains("13 commands") && !f.contains('{'), "{f}");
            } else {
                assert_eq!(run_of(&f).len(), 12, "{f}");
            }
        }
    }

    /// Images are refused by the size in their header, before they are read.
    #[test]
    fn too_many_pixels_are_refused() {
        let c = json!([
            block("a", json!(0.5), json!([0, 0.25, 0])),
            {"op":"generate_texture","preset":"wood","size":16,"object":"a","name":"wood"}
        ]);
        let (_, m) = made(json!({ "commands": c })).unwrap();
        assert!(refuse_images(&m.glb).is_ok());
        let mut glb = m.glb;
        let png = b"\x89PNG\r\n\x1a\n";
        let at = glb.windows(8).position(|w| w == png).unwrap();
        glb[at + 16..at + 20].copy_from_slice(&16_384u32.to_be_bytes());
        glb[at + 20..at + 24].copy_from_slice(&8_192u32.to_be_bytes());
        let e = refuse_images(&glb).unwrap_err();
        assert_eq!((e.exit.code(), &e.code[..]), (1, "too_much_work"));
        assert!(e.message.contains("pixels in all"), "{}", e.message);
    }

    /// A link waiting under a temporary file's name is not written through.
    #[cfg(unix)]
    #[test]
    fn a_link_at_a_temporary_name_is_left_alone() {
        let d = std::env::temp_dir().join(format!("meshforge-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let other = d.join("other");
        std::fs::write(&other, "mine").unwrap();
        let mut links = Vec::new();
        // One to a file, one to nothing.
        for (n, to) in [(0, &other), (1, &d.join("nothing"))] {
            for what in ["tmp", "old"] {
                let l = d.join(format!(".a.{}-{n}.{what}", std::process::id()));
                std::os::unix::fs::symlink(to, &l).unwrap();
                links.push(l);
            }
        }
        for t in ["one", "two"] {
            write_all(&d, &[(d.join("a"), t.as_bytes().to_vec())]).unwrap();
        }
        assert_eq!(std::fs::read(d.join("a")).unwrap(), b"two");
        assert_eq!(std::fs::read(&other).unwrap(), b"mine");
        assert!(!d.join("nothing").exists());
        assert!(links.iter().all(|l| l.is_symlink()));
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 6);
        std::fs::remove_dir_all(&d).unwrap();
    }

    const TRIAL: &str = "MESHFORGE_TEST_TRIAL";

    /// Not a test of its own: `make` with a trial that goes wrong, in a
    /// process of its own because the watch ends it.
    #[test]
    #[ignore = "run by a_bad_trial_keeps_the_model"]
    fn bad_trial() {
        let Ok(how) = std::env::var(TRIAL) else {
            return;
        };
        let (how, dir) = how.split_once(' ').unwrap();
        let build: Build = match how {
            "panic" => |_| panic!("oh no"),
            "time" => |_| loop {
                std::thread::sleep(Duration::from_secs(1));
            },
            // Only Linux measures memory: elsewhere nothing would stop this.
            #[cfg(target_os = "linux")]
            "memory" => |_| {
                let mut all = Vec::new();
                loop {
                    all.push(vec![1u8; 32 << 20]);
                    std::thread::sleep(Duration::from_millis(20));
                }
            },
            // More than any system gives: Rust ends the process at once.
            #[cfg(unix)]
            "refused" => |_| {
                std::hint::black_box(vec![1u8; 1 << 60]);
                panic!("there was room")
            },
            // Its stack runs full.
            #[cfg(unix)]
            "deep" => |_| {
                #[allow(unconditional_recursion)]
                fn down(n: u64) -> u64 {
                    let a = std::hint::black_box([n; 64]);
                    std::hint::black_box(down as fn(u64) -> u64)(n + 1) + a[(n % 64) as usize]
                }
                Err(bad(down(0).to_string()))
            },
            // A panic that cannot be caught.
            #[cfg(unix)]
            "twice" => |_| {
                struct Again;
                impl Drop for Again {
                    fn drop(&mut self) {
                        panic!("the second");
                    }
                }
                let _again = Again;
                panic!("the first")
            },
            // Code that copes with a refusal goes on.
            #[cfg(unix)]
            "reserved" => |_| {
                let mut v = Vec::<u8>::new();
                assert!(v.try_reserve_exact(1 << 60).is_err());
                eprintln!("went on");
                Err(bad("of no use"))
            },
            _ => panic!("{how}: not a trial"),
        };
        let wall = ["refused", "reserved", "deep", "twice"].contains(&how);
        if wall {
            arm();
        }
        let trials = Duration::from_secs(if how == "time" { 1 } else { 60 });
        let watch = Watch::start(
            Limits {
                time: Duration::from_secs(120),
                rss_kib: 512 << 10,
            },
            wall,
        )
        .unwrap_or_else(|e| panic!("{}", e.message));
        let c = json!([block("a", json!(0.5), json!([0, 1, 0])), red("a")]);
        let recipe = json!({"name": "box", "commands": c});
        let (out, code) = make_in(parse(recipe).unwrap(), dir, trials, &watch, build)
            .unwrap_or_else(|e| panic!("{}", e.message));
        drop(watch);
        crate::print_stdout(&format!("{}\n", out.json));
        std::process::exit(i32::from(code));
    }

    #[test]
    fn a_bad_trial_keeps_the_model() {
        for how in [
            "panic",
            "time",
            #[cfg(target_os = "linux")]
            "memory",
            #[cfg(unix)]
            "refused",
            #[cfg(unix)]
            "reserved",
            #[cfg(unix)]
            "deep",
            #[cfg(unix)]
            "twice",
        ] {
            let d = std::env::temp_dir().join(format!("meshforge-{how}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            let o = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "make::tests::bad_trial",
                    "--exact",
                    "--ignored",
                    "--nocapture",
                ])
                .env(TRIAL, format!("{how} {}", d.display()))
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&o.stdout);
            assert_eq!(o.status.code(), Some(3), "{how}: {text}");
            let err = String::from_utf8_lossy(&o.stderr);
            assert_eq!(err.contains("went on"), how == "reserved", "{how}: {err}");
            for said in ["the first", "the second"] {
                assert_eq!(err.contains(said), how == "twice", "{how}: {err}");
            }
            let at = text.find("{\"").unwrap_or_else(|| panic!("{how}: {text}"));
            let j: Value = serde_json::from_str(text[at..].trim()).unwrap();
            assert_eq!(failed(&j), ["ground"], "{how}");
            let f = j["checks"].as_array().unwrap().iter();
            let f = f.filter_map(|c| c["fix"].as_str()).collect::<String>();
            assert!(f.contains("lowest point") && !f.contains("Run {"), "{f}");
            for tail in [".glb", "_far.glb", ".png", ".json"] {
                assert!(d.join(format!("box{tail}")).is_file(), "{how} {tail}");
            }
            assert_eq!(std::fs::read_dir(&d).unwrap().count(), 4, "{how}");
            let kept = std::fs::read_to_string(d.join("box.json")).unwrap();
            assert_eq!(serde_json::from_str::<Value>(&kept).unwrap(), j, "{how}");
            std::fs::remove_dir_all(&d).unwrap();
        }
    }
}
