//! `meshforge check`: is this model ready for a game? One JSON answer with a
//! fixed list of checks, each with the measured value, its limit and a fix
//! (shape: check_schema.json, printed by `check --schema`). `make` runs the
//! same checks on what it writes.

use crate::error::{CliError, CliResult};
use crate::load::{self, Format, ModelFile};
use crate::render::material::{corner_uvs, decode_image};
use crate::{run, Out};
use meshforge::attr::{AttrDomain, MATERIAL};
use meshforge::command::{AlphaModeArg, PartIssue, Session};
use meshforge::io::gltf;
use meshforge::io::image::{sniff, ImageFormat};
use meshforge::Mesh;
use serde_json::{json, Value};

pub const SCHEMA: &str = include_str!("check_schema.json");
pub const SCHEMA_VERSION: u64 = 1;
/// Exit code of a model that was read (or made) and failed a check.
pub const EXIT_FAILED: u8 = 3;

/// What a model may cost.
#[derive(Clone, Debug, PartialEq)]
pub struct Budget {
    pub name: &'static str,
    pub triangles: u64,
    pub bytes: u64,
    /// Longest side of a texture, pixels.
    pub texture: u64,
    pub materials: Option<u64>,
}

pub const BUDGET_NAMES: [&str; 3] = ["prop", "vehicle", "animal"];

impl Budget {
    pub fn named(s: &str) -> Option<Budget> {
        let (name, triangles, bytes, materials) = match s {
            "prop" => ("prop", 5_000, 1_000_000, None),
            "vehicle" => ("vehicle", 10_000, 2_000_000, None),
            "animal" => ("animal", 10_000, 2_000_000, Some(1)),
            _ => return None,
        };
        Some(Budget {
            name,
            triangles,
            bytes,
            texture: 1024,
            materials,
        })
    }

    /// Limits given by hand replace the budget's.
    pub fn with(mut self, limits: [Option<u64>; 4]) -> Budget {
        if limits.iter().any(Option::is_some) {
            self.name = "custom";
        }
        let [t, b, x, m] = limits;
        self.triangles = t.unwrap_or(self.triangles);
        self.bytes = b.unwrap_or(self.bytes);
        self.texture = x.unwrap_or(self.texture);
        self.materials = m.or(self.materials);
        self
    }
}

/// The far version of a model, as `make` reports it.
pub struct Far {
    pub triangles: u64,
    pub target: u64,
    pub bytes: u64,
}

fn r4(x: f32) -> f64 {
    let x = f64::from(x);
    (x * 1e4).round() / 1e4 + 0.0
}

/// What to do about a failed check: words, and the commands that repair the
/// model (none: only its maker can).
type Fix = (String, Vec<Value>);

/// The commands that repair each failed check that has some.
pub type Repairs = Vec<(String, Vec<Value>)>;

#[derive(Default)]
struct Checks {
    list: Vec<Value>,
    repairs: Repairs,
}

impl Checks {
    /// `fix` is made only when the check failed.
    fn add(&mut self, id: &str, ok: bool, value: Value, limit: Value, fix: impl FnOnce() -> Fix) {
        let fix = (!ok).then(|| {
            let (mut text, commands) = fix();
            if !commands.is_empty() {
                let c: Vec<String> = commands.iter().map(Value::to_string).collect();
                text = format!("{text}. Run {}", c.join(" then "));
                self.repairs.push((id.to_string(), commands));
            }
            text
        });
        self.list
            .push(json!({"id": id, "ok": ok, "value": value, "limit": limit, "fix": fix}));
    }

    /// At most `limit`.
    fn most(&mut self, id: &str, value: u64, limit: u64, fix: impl FnOnce() -> Fix) {
        self.add(id, value <= limit, json!(value), json!(limit), fix);
    }

    fn skip(&mut self, id: &str) {
        self.add(id, true, Value::Null, Value::Null, Fix::default);
    }
}

/// `make` for each object the parts belong to, once.
fn per_object(parts: &[PartIssue], make: impl Fn(&str) -> Value) -> Vec<Value> {
    let mut names: Vec<&str> = parts.iter().map(|p| p.object.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    names.into_iter().map(make).collect()
}

fn place(p: &PartIssue) -> String {
    format!(
        "'{}': a part of {} triangles, {} x {} x {} m, centred at {}",
        p.object,
        p.triangles,
        r4(p.size[0]),
        r4(p.size[1]),
        r4(p.size[2]),
        json!(p.center.map(r4))
    )
}

/// The first few of a list of parts, one sentence each.
fn places(list: &[PartIssue]) -> String {
    let mut s: Vec<String> = list.iter().take(3).map(place).collect();
    if list.len() > 3 {
        s.push(format!("and {} more", list.len() - 3));
    }
    s.join("; ")
}

fn triangle_area(p: [[f32; 3]; 3]) -> f64 {
    let e =
        |i: usize| -> [f64; 3] { std::array::from_fn(|k| f64::from(p[i][k]) - f64::from(p[0][k])) };
    let (a, b) = (e(1), e(2));
    let c = [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ];
    (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt() * 0.5
}

/// Surface area, and the area whose triangles have no usable UVs in one of
/// `sets` (missing, not a number, or squeezed to a line or point).
fn uv_areas(m: &Mesh, sets: &[u32]) -> (f64, f64) {
    let layers: Vec<Option<Vec<[f32; 2]>>> = sets.iter().map(|&n| corner_uvs(m, n)).collect();
    let (mut all, mut bad) = (0.0, 0.0);
    for t in m.triangulate() {
        let a = triangle_area(t.map(|h| m.position(m.from_vertex(h))));
        if !a.is_finite() {
            continue;
        }
        all += a;
        let good = layers.iter().all(|l| {
            l.as_ref().is_some_and(|l| {
                let [p, q, r] = t.map(|h| l[h.index()].map(f64::from));
                let d = (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
                d.is_finite() && d.abs() > 1e-12
            })
        });
        if !good {
            bad += a;
        }
    }
    (all, bad)
}

/// Positions, normals and UVs that are not finite numbers.
fn not_finite(m: &Mesh) -> u64 {
    let bad = |v: &[f32]| u64::from(v.iter().any(|x| !x.is_finite()));
    let mut n: u64 = m.vertices().map(|v| bad(&m.position(v))).sum();
    let live: Vec<usize> = m
        .halfedges()
        .filter(|&h| m.face(h).is_some())
        .map(|h| h.index())
        .collect();
    for name in m.attr_names(AttrDomain::Corner) {
        let Some(a) = m.attr(AttrDomain::Corner, name) else {
            continue;
        };
        for &i in &live {
            n += a.as_vec2().map_or(0, |a| bad(&a[i]))
                + a.as_vec3().map_or(0, |a| bad(&a[i]))
                + a.as_vec4().map_or(0, |a| bad(&a[i]));
        }
    }
    n
}

/// Checks one binary glTF. `disk`: what it takes on disk. `file_name`
/// names a single object. The reply's `files` is null (`make` fills it).
/// Also returns the commands behind the fixes.
pub fn examine(
    glb: &[u8],
    disk: u64,
    file_name: &str,
    budget: &Budget,
    far: Option<&Far>,
) -> CliResult<(Value, Repairs)> {
    let file = ModelFile {
        path: file_name.to_string(),
        format: Format::Glb,
        bytes: glb.to_vec(),
    };
    let mut s = Session::new();
    crate::limits::apply(&mut s, Some(u64::MAX), Some(u64::MAX));
    let read = load::load_into(&mut s, &file, file_name)?;
    let mut warnings: Vec<Value> = read["warnings"].as_array().cloned().unwrap_or_default();
    let bad_file = |e: gltf::GltfError| CliError::io(format!("cannot read '{file_name}': {e}"));
    let triangles = gltf::estimate_triangles(glb).map_err(bad_file)?;
    let set = gltf::read_material_set(glb, None).map_err(bad_file)?;
    let mut c = Checks::default();

    // Cost.
    let count = |m: &Mesh| -> usize { m.faces().map(|f| m.face_degree(f).saturating_sub(2)).sum() };
    // Every object down by the same share, with a little to spare.
    let simplify = |share: f64| -> Vec<Value> {
        s.objects()
            .iter()
            .map(|o| {
                let n = (count(&o.mesh) as f64 * share.min(1.0) * 0.95) as u64;
                json!({"op": "decimate", "object": o.name, "triangles": n.max(4)})
            })
            .collect()
    };
    c.most("triangles", triangles, budget.triangles, || {
        (
            "use fewer segments or parts, or simplify".into(),
            simplify(budget.triangles as f64 / triangles as f64),
        )
    });
    let image_bytes: usize = set
        .images
        .iter()
        .filter_map(|i| i.data.as_ref())
        .map(|d| d.len())
        .sum();
    c.most("file_size", disk, budget.bytes, || {
        if image_bytes as u64 * 2 > disk {
            (format!("textures take {image_bytes} of the {disk} bytes: make them smaller or fewer (512 pixels is plenty for a small prop), or JPEG/WebP"), vec![])
        } else {
            let mesh = (disk - image_bytes as u64) as f64;
            let room = budget.bytes.saturating_sub(image_bytes as u64) as f64;
            ("fewer triangles make it smaller".into(), simplify(room / mesh))
        }
    });

    // Textures.
    let mut largest = (0u64, String::new());
    let mut unreadable: Vec<String> = Vec::new();
    for i in &set.images {
        let Some(d) = &i.data else {
            unreadable.push(match &i.uri {
                Some(u) => format!("'{}' is outside the file ({u}): embed it", i.name),
                None => format!("'{}' has no data", i.name),
            });
            continue;
        };
        let h = sniff(d);
        if let Some(h) = &h {
            let side = u64::from(h.width.max(h.height));
            if side > largest.0 {
                largest = (side, i.name.clone());
            }
        }
        let r = match h {
            // Engines read KTX2; this tool only reads its header.
            Some(h) if h.format == ImageFormat::Ktx2 && h.width > 0 => Ok(()),
            _ => decode_image(d).map(|_| ()),
        };
        if let Err(e) = r {
            unreadable.push(format!("'{}': {e}", i.name));
        }
    }
    if set.images.is_empty() {
        c.skip("texture_size");
        c.skip("textures_readable");
    } else {
        c.most("texture_size", largest.0, budget.texture, || {
            let t = format!(
                "make image '{}' at most {} pixels on its longest side",
                largest.1, budget.texture
            );
            (t, vec![])
        });
        c.most("textures_readable", unreadable.len() as u64, 0, || {
            let t = format!(
                "replace these images with PNG, JPEG or WebP ones: {}",
                unreadable.join("; ")
            );
            (t, vec![])
        });
    }

    // UVs and materials.
    let mats = s.materials();
    let (mut area, mut bad_area) = (0.0, 0.0);
    let mut no_uv: Vec<String> = Vec::new();
    let mut bare = 0u64;
    let mut bare_objects: Vec<&str> = Vec::new();
    let mut used = vec![false; mats.len()];
    let mut nan = 0;
    let mut nan_objects: Vec<&str> = Vec::new();
    for o in s.objects() {
        let m = &o.mesh;
        let layer = m.attr(AttrDomain::Face, MATERIAL).and_then(|a| a.as_i32());
        let mut mine = vec![false; mats.len()];
        let mut n = 0;
        for f in m.faces() {
            let k = layer.and_then(|l| usize::try_from(*l.get(f.index())?).ok());
            match k.filter(|&k| k < mats.len()) {
                Some(k) => mine[k] = true,
                None => n += m.face_degree(f).saturating_sub(2) as u64,
            }
        }
        if n > 0 {
            bare += n;
            bare_objects.push(&o.name);
        }
        let mut sets = vec![0u32];
        for (k, mat) in mats.iter().enumerate().filter(|(k, _)| mine[*k]) {
            used[k] = true;
            for t in [
                &mat.base_color_texture,
                &mat.metallic_roughness_texture,
                &mat.normal_texture,
                &mat.occlusion_texture,
                &mat.emissive_texture,
            ]
            .into_iter()
            .flatten()
            {
                sets.push(t.transform_uv.unwrap_or(t.uv));
            }
        }
        sets.sort_unstable();
        sets.dedup();
        let (a, b) = uv_areas(m, &sets);
        area += a;
        bad_area += b;
        if b > 0.01 * a {
            no_uv.push(o.name.clone());
        }
        let k = not_finite(m);
        if k > 0 {
            nan += k;
            nan_objects.push(&o.name);
        }
    }
    let share = if area > 0.0 { bad_area / area } else { 1.0 };
    c.add(
        "uvs",
        share <= 0.01,
        json!((share * 1e4).round() / 1e4),
        json!(0.01),
        || match no_uv.len() {
            0 => ("the model has no surface".into(), vec![]),
            _ => (
                format!(
                    "this share of the surface has no UVs or squashed ones ({}): unwrap it",
                    no_uv.join(", ")
                ),
                no_uv
                    .iter()
                    .map(|o| json!({"op": "uv_unwrap", "object": o}))
                    .collect(),
            ),
        },
    );
    c.most("materials", bare, 0, || {
        (
            format!(
                "triangles without a material (in {}): give them one",
                bare_objects.join(", ")
            ),
            bare_objects
                .iter()
                .map(|o| json!({"op": "set_material", "object": o, "name": "paint", "color": [0.5, 0.3, 0.15]}))
                .collect(),
        )
    });
    let n_mats = used.iter().filter(|&&u| u).count() as u64;
    match budget.materials {
        Some(max) => c.most("material_count", n_mats, max, || {
            (format!("use at most {max} material(s): put the colours in one texture, or in vertex colours"), vec![])
        }),
        None => c.add("material_count", true, json!(n_mats), Value::Null, Fix::default),
    }

    // Shape. Parts closer than a hair touch, scaled with the model.
    let size = s
        .objects()
        .iter()
        .filter_map(|o| o.mesh.bounding_box())
        .fold(None, |a: Option<([f32; 3], [f32; 3])>, b| {
            let (lo, hi) = a.unwrap_or((b.min, b.max));
            Some((
                std::array::from_fn(|k| lo[k].min(b.min[k])),
                std::array::from_fn(|k| hi[k].max(b.max[k])),
            ))
        })
        .map_or(0.0, |(lo, hi)| {
            (0..3).map(|k| (hi[k] - lo[k]).powi(2)).sum::<f32>().sqrt()
        });
    let size = if size.is_finite() { size } else { 1.0 };
    let r = s.part_report((size * 0.003).clamp(0.0005, 0.02), &|k| {
        // Leaf cards and the like: both sides drawn, or cut out by alpha.
        k.is_some_and(|k| {
            mats[k].double_sided
                || matches!(
                    mats[k].alpha_mode,
                    Some(AlphaModeArg::Mask | AlphaModeArg::Blend)
                )
        })
    });
    match &r.floating {
        Some(f) => c.most("floating", f.len() as u64, 0, || {
            let moves = f.iter().flat_map(|p| {
                let edge = |side: f32| -> [f64; 3] {
                    std::array::from_fn(|k| r4(p.center[k] + side * (0.5 * p.size[k] + 0.001)))
                };
                [
                    json!({"op": "select", "object": p.object, "select": {"in_box": {"min": edge(-1.0), "max": edge(1.0)}}}),
                    json!({"op": "transform", "object": p.object, "translate": p.offset.map(r4)}),
                ]
            });
            (
                format!("nothing holds these up: {}. Move each until it touches", places(f)),
                moves.collect(),
            )
        }),
        None => {
            c.skip("floating");
            warnings.push(json!(format!("{} separate parts are too many to look for floating ones", r.parts)));
        }
    }
    let ground = (size * 0.005).max(0.005);
    c.add(
        "ground",
        r.lowest.abs() <= ground,
        json!(r4(r.lowest)),
        json!(r4(ground)),
        || {
            let up = [0.0, r4(-r.lowest), 0.0];
            (
                format!("the lowest point is at y = {}: move every object", r4(r.lowest)),
                s.objects()
                    .iter()
                    .map(|o| json!({"op": "transform", "object": o.name, "target": "object", "translate": up}))
                    .collect(),
            )
        },
    );
    c.most("open_surfaces", r.open.len() as u64, 0, || {
        (
            format!("holes show the inside: {}. Close them (thin sheets: solidify them, or make their material double-sided)", places(&r.open)),
            [
                // The new faces have no UVs yet.
                per_object(&r.open, |o| json!({"op": "fill", "object": o})),
                per_object(&r.open, |o| json!({"op": "uv_unwrap", "object": o})),
            ]
            .concat(),
        )
    });
    c.most("inside_out", r.inside_out.len() as u64, 0, || {
        (
            format!("faces point inwards: {}. Turn them", places(&r.inside_out)),
            per_object(
                &r.inside_out,
                |o| json!({"op": "recalculate_normals", "object": o}),
            ),
        )
    });
    c.most("finite", nan, 0, || {
        (
            format!(
                "numbers that are not finite (NaN) in {}: rebuild it",
                nan_objects.join(", ")
            ),
            vec![],
        )
    });

    // Skin.
    let (mut skinned, mut bad_sum, mut most) = (Vec::new(), 0u64, 0u64);
    for o in s.objects() {
        let Some(w) = o.mesh.skin_weights() else {
            continue;
        };
        for v in o.mesh.vertices() {
            let i = w.get(v.index());
            let sum: f32 = i.iter().map(|i| i.weight).sum();
            if !sum.is_finite() || (sum - 1.0).abs() > 1e-3 {
                bad_sum += 1;
            }
            most = most.max(i.iter().filter(|i| i.weight > 0.0).count() as u64);
        }
        skinned.push(&o.name);
    }
    match skinned.len() {
        1.. => {
            c.most("skin_weights", bad_sum, 0, || {
                (
                    "vertices whose weights do not sum to 1: normalize them, or weight the mesh again with auto_weights".into(),
                    skinned.iter().map(|o| json!({"op": "weights_normalize", "object": o})).collect(),
                )
            });
            c.most("skin_influences", most, 4, || {
                (
                    "at most 4 joints per vertex".into(),
                    skinned
                        .iter()
                        .map(|o| json!({"op": "weights_limit", "object": o, "limit": 4}))
                        .collect(),
                )
            });
        }
        0 => {
            c.skip("skin_weights");
            c.skip("skin_influences");
        }
    }
    match far {
        Some(f) => c.most("far_triangles", f.triangles, f.target, || {
            ("the far version could not be made this simple without losing parts: build the model from fewer separate parts, or with rounder shapes that can be simplified".into(), vec![])
        }),
        None => c.skip("far_triangles"),
    }

    let failed: Vec<Value> = c
        .list
        .iter()
        .filter(|x| x["ok"] == json!(false))
        .map(|x| x["id"].clone())
        .collect();
    let reply = json!({
        "schema_version": SCHEMA_VERSION,
        "ok": failed.is_empty(),
        "name": file_name,
        "budget": budget.name,
        "triangles": triangles,
        "bytes": disk,
        "far": far.map(|f| json!({"triangles": f.triangles, "target": f.target, "bytes": f.bytes})),
        "failed": failed,
        "checks": c.list,
        "warnings": warnings,
        "files": null,
    });
    Ok((reply, c.repairs))
}

/// A result for people.
pub fn text(j: &Value) -> String {
    let mut t = format!(
        "{}: {} ({} budget)\n",
        j["name"].as_str().unwrap_or(""),
        if j["ok"] == json!(true) {
            "pass"
        } else {
            "FAIL"
        },
        j["budget"].as_str().unwrap_or("")
    );
    for c in j["checks"].as_array().into_iter().flatten() {
        let of = match &c["limit"] {
            Value::Null => String::new(),
            l => format!(" (limit {l})"),
        };
        let value = match &c["value"] {
            Value::Null => "does not apply".to_string(),
            v => v.to_string(),
        };
        let ok = if c["ok"] == json!(true) {
            "ok  "
        } else {
            "FAIL"
        };
        t.push_str(&format!(
            "  {ok} {}: {value}{of}\n",
            c["id"].as_str().unwrap_or("")
        ));
        if let Some(f) = c["fix"].as_str() {
            t.push_str(&format!("       fix: {f}\n"));
        }
    }
    for w in j["warnings"].as_array().into_iter().flatten() {
        t.push_str(&format!("  warning: {}\n", w.as_str().unwrap_or("")));
    }
    t
}

/// The reply and its exit code.
pub fn finish(j: Value) -> (Out, u8) {
    let code = if j["ok"] == json!(true) {
        0
    } else {
        EXIT_FAILED
    };
    let text = text(&j);
    (Out { json: j, text }, code)
}

/// `meshforge check FILE`.
pub fn check(path: &str, budget: &Budget) -> CliResult<(Out, u8)> {
    let name = load::stem(path);
    let (glb, disk) = if path.to_ascii_lowercase().ends_with(".mfs") {
        if !std::path::Path::new(path).exists() {
            return Err(CliError::io(format!("session '{path}' does not exist"))
                .hint("create it with 'meshforge apply --session FILE.mfs -e <command>'"));
        }
        let mut s = crate::session_file::SessionFile::open(path)?.1;
        let glb = run::export_glb(&mut s)?.0;
        let n = glb.len() as u64;
        (glb, n)
    } else {
        let f = load::read_model(path)?;
        match f.format {
            Format::Glb => {
                let n = f.bytes.len() as u64;
                (f.bytes, n)
            }
            // The .gltf with the files it names; read_model has put them
            // into one document.
            Format::Gltf => {
                let n = load::size_on_disk(path);
                (f.bytes, n)
            }
            Format::Obj | Format::Stl => {
                let mut s = Session::new();
                load::load_into(&mut s, &f, &name)?;
                let n = f.bytes.len() as u64;
                (run::export_glb(&mut s)?.0, n)
            }
        }
    };
    Ok(finish(examine(&glb, disk, &name, budget, None)?.0))
}
