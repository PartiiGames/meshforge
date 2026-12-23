//! meshforge side of the bench-blender comparison.
//!
//! ```sh
//! target/release/meshforge-bench --cases bench-blender/cases.json --threads T \
//!   [--repeat R] [--warmup W] [--case NAME]... --out meshforge.json \
//!   [--mesh-out DIR]
//! ```
//!
//! `--mesh-out DIR` writes, untimed, the last repeat's result mesh of every
//! case to `DIR/<case>.mfbq` (and the input to `DIR/<case>.input.mfbq`, the
//! .glb of `gltf_export` to `DIR/<case>.glb`) for `bench-quality`.
//!
//! Implements the contract in `bench-blender/README.md`: the same input
//! generators (vertex order and winding), the same cases, only the op timed,
//! and the `meshforge-bench-results/1` JSON schema.

use meshforge::io::gltf::export_glb;
use meshforge::ops::{
    bevel_edges, boolean_with_report, decimate, edges_by_angle, extrude_faces, merge_by_distance,
    mirror, subdivide_catmull_clark, vertex_normals, Axis, BevelOptions, BooleanOp, BooleanOptions,
    DecimateOptions, DecimateTarget, MirrorOptions, NormalTopology,
};
use meshforge::{FaceId, Mesh, Point3, Scene};
use meshforge_bench::meshfile::MeshFile;
mod texgen;
use serde_json::{json, Value};
use std::hint::black_box;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Instant;

/// The shipped CLI's allocator policy: the same source file as the CLI.
#[path = "../../meshforge-cli/src/alloc.rs"]
mod alloc;
mod anim;

mod cloth;
mod hair;
mod hair_cards;
mod bake;
mod edit;
mod normals;
mod edit_b;
mod modwrap;
mod modstack;
mod deform;
mod rig_weights;
mod mod_weld;
mod shapes;
mod uvparity;

const SCHEMA: &str = "meshforge-bench-results/1";

struct Args {
    cases: String,
    threads: usize,
    repeat: Option<usize>,
    warmup: Option<usize>,
    case: Vec<String>,
    out: String,
    mesh_out: Option<String>,
    /// Child mode of the memory pass: one case, one untimed op call, prints
    /// `MEM <json>` and writes nothing else.
    mem_pass: bool,
    /// Writes the selected cases' input files (`gltf_roundtrip`) to this
    /// directory and exits (run once before both sides; README "Textured
    /// glTF round trip").
    write_inputs: Option<String>,
}

fn usage() -> &'static str {
    "usage: meshforge-bench --cases cases.json --threads T [--repeat R] [--warmup W] [--case NAME]... --out meshforge.json [--mesh-out DIR]\n       meshforge-bench --cases cases.json [--case NAME]... --write-inputs DIR   (input files of the gltf_roundtrip cases)\n       env MESHFORGE_BENCH_MEM=0 skips the memory pass (one child process per case, see README \"Peak memory\")"
}

fn parse_args() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    let (mut cases, mut threads, mut repeat, mut warmup, mut out) = (None, None, None, None, None);
    let mut case = Vec::new();
    let mut mesh_out = None;
    let mut mem_pass = false;
    let mut write_inputs = None;
    let num = |s: Option<String>, f: &str| -> Result<usize, String> {
        s.ok_or(format!("{f} needs a value"))?
            .parse::<usize>()
            .map_err(|e| format!("{f}: {e}"))
    };
    while let Some(a) = it.next() {
        match a.as_str() {
            "--cases" => cases = Some(it.next().ok_or("--cases needs a value")?),
            "--threads" => threads = Some(num(it.next(), "--threads")?),
            "--repeat" => repeat = Some(num(it.next(), "--repeat")?),
            "--warmup" => warmup = Some(num(it.next(), "--warmup")?),
            "--case" => case.push(it.next().ok_or("--case needs a value")?),
            "--out" => out = Some(it.next().ok_or("--out needs a value")?),
            "--mesh-out" => mesh_out = Some(it.next().ok_or("--mesh-out needs a value")?),
            "--mem-pass" => mem_pass = true,
            "--write-inputs" => {
                write_inputs = Some(it.next().ok_or("--write-inputs needs a value")?)
            }
            "-h" | "--help" => return Err(usage().to_string()),
            x => return Err(format!("unknown option {x}\n{}", usage())),
        }
    }
    let threads = match (threads, &write_inputs) {
        (None, Some(_)) => 1,
        (t, _) => t.ok_or("--threads is required")?,
    };
    if threads == 0 {
        return Err("--threads must be at least 1".into());
    }
    Ok(Args {
        cases: cases.ok_or("--cases is required")?,
        threads,
        repeat,
        warmup,
        case,
        out: if mem_pass || write_inputs.is_some() {
            out.unwrap_or_default()
        } else {
            out.ok_or("--out is required")?
        },
        mesh_out,
        mem_pass,
        write_inputs,
    })
}

// ---------------------------------------------------------------------------
// Input generators (bench-blender/README.md, "Input generators").
// Positions are computed in f64 and stored as f32.
// ---------------------------------------------------------------------------

struct Input {
    pos: Vec<Point3>,
    corners: Vec<u32>,
    offsets: Vec<u32>,
    /// `param_set` inputs: artist UVs, seams and pins (put on the mesh).
    uv_extras: Option<uvparity::UvExtras>,
    /// `scene` inputs: per input corner, the lightmap UV (v down), put on
    /// the mesh as `uv1`.
    uv1: Option<Vec<[f32; 2]>>,
}

impl Input {
    fn new() -> Self {
        Input {
            pos: Vec::new(),
            corners: Vec::new(),
            offsets: vec![0],
            uv_extras: None,
            uv1: None,
        }
    }
    fn p(&mut self, x: f64, y: f64, z: f64) {
        self.pos.push([x as f32, y as f32, z as f32]);
    }
    fn face(&mut self, c: &[u32]) {
        self.corners.extend_from_slice(c);
        self.offsets.push(self.corners.len() as u32);
    }
    fn mesh(&self) -> Result<Mesh, String> {
        let (mut m, rep) = Mesh::from_flat_polygons(&self.pos, &self.corners, &self.offsets)
            .map_err(|e| e.to_string())?;
        if let Some(x) = &self.uv_extras {
            if !rep.is_clean() {
                return Err("param_set: the input did not build cleanly".into());
            }
            uvparity::apply(&mut m, &rep.corner_origin, x)?;
        }
        if let Some(uv) = &self.uv1 {
            use meshforge::attr::{uv_name, AttrData, AttrDomain};
            let layer: Vec<[f32; 2]> = (0..m.halfedge_slots())
                .map(|h| match rep.corner_origin.get(h) {
                    Some(&c) if c != u32::MAX => uv[c as usize],
                    _ => [0.0; 2],
                })
                .collect();
            m.set_attr(AttrDomain::Corner, &uv_name(1), AttrData::Vec2(layer))
                .map_err(|_| "scene: uv1 layer length")?;
        }
        Ok(m)
    }
}

fn f(params: &Value, k: &str, default: f64) -> f64 {
    params.get(k).and_then(Value::as_f64).unwrap_or(default)
}
fn u(params: &Value, k: &str) -> Result<u32, String> {
    params
        .get(k)
        .and_then(Value::as_u64)
        .map(|x| x as u32)
        .ok_or(format!("input param {k} missing"))
}
fn center(params: &Value) -> [f64; 3] {
    let c = params.get("center").and_then(Value::as_array);
    std::array::from_fn(|i| {
        c.and_then(|c| c.get(i))
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
    })
}

fn gen_grid(n: u32, size: f64, c: [f64; 3]) -> Input {
    let mut g = Input::new();
    let w = n + 1;
    g.pos.reserve((w * w) as usize);
    for j in 0..=n {
        for i in 0..=n {
            g.p(
                c[0] - size / 2.0 + size * i as f64 / n as f64,
                c[1] - size / 2.0 + size * j as f64 / n as f64,
                c[2],
            );
        }
    }
    g.corners.reserve(4 * (n * n) as usize);
    for j in 0..n {
        for i in 0..n {
            let v = j * w + i;
            g.face(&[v, v + 1, v + 1 + w, v + w]);
        }
    }
    g
}

fn gen_grid_split(n: u32, size: f64, c: [f64; 3]) -> Input {
    let g = gen_grid(n, size, c);
    let mut s = Input::new();
    s.pos = g.corners.iter().map(|&v| g.pos[v as usize]).collect();
    s.corners = (0..g.corners.len() as u32).collect();
    s.offsets = g.offsets;
    s
}

fn gen_cube(n: u32, size: f64) -> Result<Input, String> {
    if n == 0 {
        return Err("cube n must be >= 1".into());
    }
    let h = size / 2.0;
    let corner = |k: u32| -> [f64; 3] {
        let c = |b: u32| if k & b != 0 { h } else { -h };
        [c(1), c(2), c(4)]
    };
    let quads = [
        [0, 4, 6, 2],
        [1, 3, 7, 5],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 2, 3, 1],
        [4, 5, 7, 6],
    ];
    let mut g = Input::new();
    if n == 1 {
        for k in 0..8u32 {
            let p = corner(k);
            g.p(p[0], p[1], p[2]);
        }
        for q in quads {
            g.face(&q);
        }
        return Ok(g);
    }
    // n > 1: each side is an n x n bilinear grid; shared border vertices are
    // welded in first-seen order (side order above, then row-major within the
    // side), keyed on coordinates rounded to 9 decimals (README).
    let mut index: std::collections::HashMap<[i64; 3], u32> = std::collections::HashMap::new();
    let w = (n + 1) as usize;
    let mut ids = vec![0u32; w * w];
    for q in quads {
        let [a, b, c, d] = q.map(corner);
        for jj in 0..=n {
            for ii in 0..=n {
                let (uu, vv) = (ii as f64 / n as f64, jj as f64 / n as f64);
                let p: [f64; 3] = std::array::from_fn(|k| {
                    (1.0 - uu) * (1.0 - vv) * a[k]
                        + uu * (1.0 - vv) * b[k]
                        + uu * vv * c[k]
                        + (1.0 - uu) * vv * d[k]
                });
                let key = p.map(|x| (x * 1e9).round() as i64);
                let next = g.pos.len() as u32;
                let id = *index.entry(key).or_insert(next);
                if id == next {
                    g.p(p[0], p[1], p[2]);
                }
                ids[jj as usize * w + ii as usize] = id;
            }
        }
        for jj in 0..n as usize {
            for ii in 0..n as usize {
                g.face(&[
                    ids[jj * w + ii],
                    ids[jj * w + ii + 1],
                    ids[(jj + 1) * w + ii + 1],
                    ids[(jj + 1) * w + ii],
                ]);
            }
        }
    }
    Ok(g)
}

fn gen_uv_sphere(s: u32, r: u32, radius: f64) -> Input {
    use std::f64::consts::PI;
    let mut g = Input::new();
    g.p(0.0, 0.0, radius);
    for k in 1..r {
        let th = PI * k as f64 / r as f64;
        for j in 0..s {
            let ph = 2.0 * PI * j as f64 / s as f64;
            g.p(
                radius * th.sin() * ph.cos(),
                radius * th.sin() * ph.sin(),
                radius * th.cos(),
            );
        }
    }
    g.p(0.0, 0.0, -radius);
    let south = 1 + s * (r - 1);
    let rv = |k: u32, j: u32| 1 + (k - 1) * s + (j % s);
    for j in 0..s {
        g.face(&[0, rv(1, j), rv(1, j + 1)]);
    }
    for k in 1..r - 1 {
        for j in 0..s {
            g.face(&[rv(k, j), rv(k + 1, j), rv(k + 1, j + 1), rv(k, j + 1)]);
        }
    }
    for j in 0..s {
        g.face(&[south, rv(r - 1, j + 1), rv(r - 1, j)]);
    }
    g
}

/// `cylinder {segments s, radius, height, center}` along z (boolean cases):
/// bottom ring `j` at `center + (r cos φ, r sin φ, -h/2)`, `φ = 2πj/s`, then
/// the top ring at `+h/2`; side quads `[b_j, b_j+1, t_j+1, t_j]`, then the
/// bottom cap `[b_s-1 .. b_0]` and the top cap `[t_0 .. t_s-1]`.
fn gen_cylinder(g: &mut Input, s: u32, r: f64, h: f64, c: [f64; 3]) {
    use std::f64::consts::PI;
    let o = g.pos.len() as u32;
    for z in [c[2] - h / 2.0, c[2] + h / 2.0] {
        for j in 0..s {
            let ph = 2.0 * PI * j as f64 / s as f64;
            g.p(c[0] + r * ph.cos(), c[1] + r * ph.sin(), z);
        }
    }
    for j in 0..s {
        let k = (j + 1) % s;
        g.face(&[o + j, o + k, o + s + k, o + s + j]);
    }
    let bottom: Vec<u32> = (0..s).rev().map(|j| o + j).collect();
    g.face(&bottom);
    let top: Vec<u32> = (0..s).map(|j| o + s + j).collect();
    g.face(&top);
}

/// `disc {rings, segments, radius, center}` in the xy plane, facing +z
/// (cloth cases): vertex 0 at the centre, then ring `k = 1..=rings` at
/// radius `radius k / rings`, vertex `j` at angle `2πj/segments`; a fan
/// `[0, r1_j, r1_j+1]` round the centre, then quads
/// `[rk_j, rk+1_j, rk+1_j+1, rk_j+1]`.
fn gen_disc(rings: u32, s: u32, radius: f64, c: [f64; 3]) -> Input {
    use std::f64::consts::PI;
    let mut g = Input::new();
    g.p(c[0], c[1], c[2]);
    for k in 1..=rings {
        let r = radius * k as f64 / rings as f64;
        for j in 0..s {
            let ph = 2.0 * PI * j as f64 / s as f64;
            g.p(c[0] + r * ph.cos(), c[1] + r * ph.sin(), c[2]);
        }
    }
    let v = |k: u32, j: u32| 1 + (k - 1) * s + (j % s);
    for j in 0..s {
        g.face(&[0, v(1, j), v(1, j + 1)]);
    }
    for k in 1..rings {
        for j in 0..s {
            g.face(&[v(k, j), v(k + 1, j), v(k + 1, j + 1), v(k, j + 1)]);
        }
    }
    g
}

/// The second operand of a boolean case (the first is built by `gen_input`).
fn gen_input_b(input: &Value) -> Result<Input, String> {
    let gen = input.get("generator").and_then(Value::as_str).unwrap_or("");
    let p = input.get("params").cloned().unwrap_or(json!({}));
    match gen {
        "uv_sphere_pair" => {
            let mut g = gen_uv_sphere(u(&p, "segments")?, u(&p, "rings")?, f(&p, "radius", 1.0));
            let off: [f64; 3] =
                std::array::from_fn(|i| p["offset"].get(i).and_then(Value::as_f64).unwrap_or(0.0));
            for q in &mut g.pos {
                for k in 0..3 {
                    q[k] = (q[k] as f64 + off[k]) as f32;
                }
            }
            Ok(g)
        }
        "sphere_cylinder_grid" => {
            let n = u(&p, "grid_n")?;
            let sp = f(&p, "spacing", 0.5);
            let mut g = Input::new();
            for j in 0..n {
                for i in 0..n {
                    let c = [
                        (i as f64 - (n - 1) as f64 / 2.0) * sp,
                        (j as f64 - (n - 1) as f64 / 2.0) * sp,
                        0.0,
                    ];
                    gen_cylinder(
                        &mut g,
                        u(&p, "cyl_segments")?,
                        f(&p, "cyl_radius", 0.1),
                        f(&p, "cyl_height", 3.0),
                        c,
                    );
                }
            }
            Ok(g)
        }
        g => Err(format!("generator {g} has no second operand")),
    }
}

/// Repository root (the parent of the cases file's directory): `obj_file`
/// inputs are paths relative to it.
static REPO_ROOT: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// A mesh file from the repository: positions and polygons only, in OBJ
/// corner order (the CC0 body; read as numbers, never rendered).
fn gen_obj_file(path: &str) -> Result<Input, String> {
    let root = REPO_ROOT.get().cloned().unwrap_or_default();
    let full = root.join(path);
    let text = std::fs::read_to_string(&full).map_err(|e| format!("{}: {e}", full.display()))?;
    let mut g = Input::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        match it.next() {
            Some("v") => {
                let c: Vec<f64> = it
                    .take(3)
                    .map(|x| x.parse::<f64>().map_err(|e| e.to_string()))
                    .collect::<Result<_, _>>()?;
                if c.len() != 3 {
                    return Err(format!("{path}: short vertex line"));
                }
                g.p(c[0], c[1], c[2]);
            }
            Some("f") => {
                let n = g.pos.len() as i64;
                let idx: Vec<u32> = it
                    .map(|w| {
                        let i: i64 = w
                            .split('/')
                            .next()
                            .unwrap_or("")
                            .parse()
                            .map_err(|e: std::num::ParseIntError| e.to_string())?;
                        Ok((if i < 0 { n + i } else { i - 1 }) as u32)
                    })
                    .collect::<Result<_, String>>()?;
                g.face(&idx);
            }
            _ => {}
        }
    }
    Ok(g)
}

/// Where `bench-blender/fetch_scene.py` + `scene_export.py` put the scene
/// OBJs (`$MESHFORGE_SCENE_DIR`, else `<repo>/.cache/scenes`).
fn scene_dir(root: &std::path::Path) -> std::path::PathBuf {
    match std::env::var_os("MESHFORGE_SCENE_DIR") {
        Some(d) if !d.is_empty() => d.into(),
        _ => root.join(".cache").join("scenes"),
    }
}

/// A scene from `bench-blender/scenes.json`: the OBJ `scene_export.py`
/// wrote (checked against the manifest's sha256): positions, polygons and,
/// per corner, the lightmap UV (`vt`, stored as `1 - v` like Blender's
/// result files).
fn gen_scene(name: &str) -> Result<Input, String> {
    let root = REPO_ROOT.get().cloned().unwrap_or_default();
    let man_path = root.join("bench-blender").join("scenes.json");
    let man_text = std::fs::read_to_string(&man_path).map_err(|e| format!("{}: {e}", man_path.display()))?;
    let man: Value = serde_json::from_str(&man_text).map_err(|e| format!("{}: {e}", man_path.display()))?;
    let want = man["scenes"][name]["obj_sha256"]
        .as_str()
        .ok_or_else(|| format!("scenes.json: no scene {name}"))?;
    let path = scene_dir(&root).join(format!("{name}.obj"));
    let data = std::fs::read(&path).map_err(|e| format!("{}: {e} (run bench-blender/fetch_scene.py)", path.display()))?;
    if meshforge_bench::sha256::hex(&data) != want {
        return Err(format!("{}: sha256 mismatch (run bench-blender/fetch_scene.py)", path.display()));
    }
    let text = std::str::from_utf8(&data).map_err(|e| e.to_string())?;
    let num = |w: Option<&str>| -> Result<f64, String> { w.ok_or("short line")?.parse::<f64>().map_err(|e| e.to_string()) };
    let idx = |w: &str| -> Result<usize, String> {
        let i: usize = w.parse().map_err(|e: std::num::ParseIntError| e.to_string())?;
        i.checked_sub(1).ok_or_else(|| "OBJ index 0".to_string())
    };
    let mut g = Input::new();
    let mut vts: Vec<[f32; 2]> = Vec::new();
    let mut uv: Vec<[f32; 2]> = Vec::new();
    let mut face: Vec<u32> = Vec::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        match it.next() {
            Some("v") => {
                let (x, y, z) = (num(it.next())?, num(it.next())?, num(it.next())?);
                g.p(x, y, z);
            }
            Some("vt") => {
                let (u, v) = (num(it.next())? as f32, num(it.next())? as f32);
                vts.push([u, 1.0 - v]);
            }
            Some("f") => {
                face.clear();
                for w in it {
                    let mut s = w.split('/');
                    let vi = idx(s.next().unwrap_or(""))?;
                    let ti = idx(s.next().unwrap_or(""))?;
                    if vi >= g.pos.len() {
                        return Err(format!("{name}: vertex index out of range"));
                    }
                    face.push(vi as u32);
                    uv.push(*vts.get(ti).ok_or_else(|| format!("{name}: vt index out of range"))?);
                }
                g.face(&face);
            }
            _ => {}
        }
    }
    g.uv1 = Some(uv);
    Ok(g)
}

fn gen_input(input: &Value) -> Result<Input, String> {
    let gen = input
        .get("generator")
        .and_then(Value::as_str)
        .ok_or("input.generator missing")?;
    let p = input.get("params").cloned().unwrap_or(json!({}));
    if let Some(r) = edit_b::gen(gen, &p) {
        return r;
    }
    if let Some(r) = modstack::gen(gen, &p) {
        return r;
    }
    if let Some(r) = deform::gen(gen, &p) {
        return r;
    }
    if let Some(r) = rig_weights::gen(gen, &p) {
        return r;
    }
    if let Some(r) = mod_weld::gen(gen, &p) {
        return r;
    }
    match gen {
        "param_set" => uvparity::param_set(&p, &REPO_ROOT.get().cloned().unwrap_or_default()),
        "obj_file" => gen_obj_file(
            p.get("path")
                .and_then(Value::as_str)
                .ok_or("input param path missing")?,
        ),
        "scene" => gen_scene(p.get("name").and_then(Value::as_str).ok_or("input param name missing")?),
        "grid" => Ok(gen_grid(u(&p, "n")?, f(&p, "size", 2.0), center(&p))),
        "disc" => Ok(gen_disc(
            u(&p, "rings")?,
            u(&p, "segments")?,
            f(&p, "radius", 1.0),
            center(&p),
        )),
        "terrain" => {
            let mut g = gen_grid(u(&p, "n")?, f(&p, "size", 2.0), [0.0; 3]);
            let (amp, detail) = (f(&p, "amp", 0.3), f(&p, "detail", 0.0));
            // Recompute from the f64 grid coordinates, as blender_bench.py does.
            let (n, size) = (u(&p, "n")? as f64, f(&p, "size", 2.0));
            let w = n as usize + 1;
            for (k, q) in g.pos.iter_mut().enumerate() {
                let (i, j) = ((k % w) as f64, (k / w) as f64);
                let (x, y) = (-size / 2.0 + size * i / n, -size / 2.0 + size * j / n);
                q[2] = bake::terrain_z(x, y, amp, detail) as f32;
            }
            Ok(g)
        }
        "room" => {
            let (pos, quads) = bake::room_polygons(u(&p, "n")?);
            let mut g = Input::new();
            g.pos = pos;
            for q in &quads {
                g.face(q);
            }
            Ok(g)
        }
        "torus_grid" => {
            // Built by the bake module (same vertex order); returned as polygons.
            let m = bake::torus_grid(u(&p, "n")?, u(&p, "m")?, f(&p, "major_radius", 1.0), f(&p, "minor_radius", 0.3))?;
            let mut g = Input::new();
            g.pos = m.positions().to_vec();
            for fc in m.faces() {
                let c: Vec<u32> = m.face_vertices(fc).map(|v| v.index() as u32).collect();
                g.face(&c);
            }
            Ok(g)
        }
        "grid_split" => Ok(gen_grid_split(u(&p, "n")?, f(&p, "size", 2.0), center(&p))),
        "cube" => gen_cube(u(&p, "n").unwrap_or(1), f(&p, "size", 2.0)),
        "uv_sphere" => Ok(gen_uv_sphere(
            u(&p, "segments")?,
            u(&p, "rings")?,
            f(&p, "radius", 1.0),
        )),
        "uv_sphere_cut" => edit::gen_uv_sphere_cut(&p),
        // Shape builders: no input mesh (their input is op_params).
        "none" => Ok(Input::new()),
        // Hair: strands are built by the op's runner (hair.rs), untimed.
        "strands_ball" => Ok(Input::new()),
        "cylinder" => {
            let mut g = Input::new();
            gen_cylinder(
                &mut g,
                u(&p, "segments")?,
                f(&p, "radius", 1.0),
                f(&p, "height", 1.0),
                center(&p),
            );
            Ok(g)
        }
        // gltf_roundtrip: the file comes from --write-inputs; its mesh is this sphere.
        "pbr_glb" => Ok(gen_uv_sphere(u(&p, "segments")?, u(&p, "rings")?, 1.0)),
        // anim_import / anim_export: the file comes from --write-inputs; its mesh is this tube.
        "anim_glb" => Ok(anim::gen_tube(
            u(&p, "around")?,
            u(&p, "rings")?,
            f(&p, "length", 4.0),
            f(&p, "radius", 0.25),
        )),
        // stl_import: the inner mesh, fan-triangulated (the file is written by the op).
        "stl_file" => Ok(shapes::stl_input(&gen_input(&p["mesh"])?)),
        // Boolean inputs: the first operand is a UV sphere (gen_input_b builds B).
        "uv_sphere_pair" | "sphere_cylinder_grid" => Ok(gen_uv_sphere(
            u(&p, "segments")?,
            u(&p, "rings")?,
            f(&p, "radius", 1.0),
        )),
        g => Err(format!("unknown generator {g}")),
    }
}

// ---------------------------------------------------------------------------
// Ops
// ---------------------------------------------------------------------------

fn counts(m: &Mesh) -> Value {
    json!({ "verts": m.num_vertices(), "edges": m.num_edges(), "faces": m.num_faces() })
}

/// A prepared op: `run` takes a fresh copy of the input and returns the
/// elapsed op time plus the resulting mesh (for counts).
type Runner = Box<dyn Fn(Mesh) -> Result<(f64, Mesh, Value), String>>;

fn timed<T>(f: impl FnOnce() -> T) -> (f64, T) {
    // Armed only in the untimed memory pass (one swap otherwise, outside the clock).
    let mem = MEM_ARMED.swap(false, Ordering::SeqCst).then(mem::begin);
    let t = Instant::now();
    let r = f();
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    if let Some(b) = mem {
        *MEM_SAMPLE.lock().unwrap_or_else(|e| e.into_inner()) = Some(mem::end(b));
    }
    (ms, r)
}

/// Set by `mem_pass`: the next `timed` call (the op's first, the same region
/// the timer covers) records its peak memory into `MEM_SAMPLE`.
static MEM_ARMED: AtomicBool = AtomicBool::new(false);
static MEM_SAMPLE: Mutex<Option<Value>> = Mutex::new(None);

/// Peak resident memory of one op, Linux only (README "Peak memory"); the
/// Blender side (blender_bench.py `mem_pass`) does the same steps.
mod mem {
    use serde_json::{json, Value};

    fn status_kib(key: &str) -> Option<u64> {
        let s = std::fs::read_to_string("/proc/self/status").ok()?;
        s.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))
            .and_then(|v| v.split_whitespace().next()?.parse().ok())
    }

    pub struct Begin {
        reset_ok: bool,
        hwm_before: u64,
        rss_before: u64,
    }

    /// Resets the kernel's peak-RSS mark (VmHWM) to the current RSS and
    /// reads the RSS just before the op.
    pub fn begin() -> Option<Begin> {
        let hwm_before = status_kib("VmHWM")?;
        let reset_ok = std::fs::write("/proc/self/clear_refs", "5").is_ok();
        let rss_before = status_kib("VmRSS")?;
        Some(Begin {
            reset_ok,
            hwm_before,
            rss_before,
        })
    }

    pub fn end(b: Option<Begin>) -> Value {
        let Some(b) = b else {
            return json!({ "status": "unsupported", "method": "none (no /proc)" });
        };
        let (Some(peak), Some(rss_after)) = (status_kib("VmHWM"), status_kib("VmRSS")) else {
            return json!({ "status": "unsupported", "method": "none (no VmHWM)" });
        };
        json!({
            "status": if b.reset_ok || peak > b.hwm_before { "ok" } else { "unknown" },
            "method": if b.reset_ok { "linux-vmhwm-clear_refs" } else { "linux-vmhwm-noreset (lower bound)" },
            "reset_ok": b.reset_ok,
            "malloc_trim": super::trim_supported(),
            "allocator_reset": super::ALLOCATOR_RESET,
            "rss_before_kib": b.rss_before,
            "peak_kib": peak,
            "rss_after_kib": rss_after,
            "op_peak_extra_kib": peak.saturating_sub(b.rss_before),
        })
    }
}

/// Returns the allocator's free memory to the OS before the memory pass
/// measures, so the op cannot reuse pages left resident by setup; Blender's
/// side does the same (zero jemalloc decay). glibc `malloc_trim(0)` ignores
/// the retain thresholds `alloc::configure` sets.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn trim() {
    unsafe extern "C" {
        fn malloc_trim(pad: usize) -> i32;
    }
    // SAFETY: glibc's malloc_trim takes no pointers and is thread-safe.
    unsafe {
        malloc_trim(0);
    }
}
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn trim() {}

const ALLOCATOR_RESET: &str = "glibc malloc_trim(0) (system allocator)";

fn trim_supported() -> bool {
    cfg!(all(target_os = "linux", target_env = "gnu"))
}

/// Memory-pass child (`--mem-pass`, a fresh process per case): setup and the
/// input copy on the main thread, malloc_trim, then one untimed op call on the
/// rayon pool (as timed), its first `timed()` region measured.
fn mem_pass(case: &Value, pool: &rayon::ThreadPool) -> Value {
    let out = (|| -> Result<Value, String> {
        let input = case.get("input").ok_or("input missing")?;
        let gen = gen_input(input)?;
        let base = if input["generator"].as_str() == Some("none") {
            Mesh::new()
        } else {
            gen.mesh()?
        };
        drop(gen);
        // The op runs on the pool, as timed (the runner is not Send, so it is
        // prepared there too); its untimed preparation happens before the trim.
        pool.install(|| {
            let (_, runner) = prepare(case, input)?;
            let m = base.clone();
            trim();
            *MEM_SAMPLE.lock().unwrap_or_else(|e| e.into_inner()) = None;
            MEM_ARMED.store(true, Ordering::SeqCst);
            let r = runner(m);
            MEM_ARMED.store(false, Ordering::SeqCst);
            let sample = MEM_SAMPLE.lock().unwrap_or_else(|e| e.into_inner()).take();
            match (r, sample) {
                (Err(e), _) => Err(e),
                (Ok(_), None) => Err("op did not call timed()".into()),
                (Ok(_), Some(v)) => Ok(v),
            }
        })
    })();
    out.unwrap_or_else(|e| json!({ "status": "error", "error": e }))
}

/// Runs the memory pass of one case in a fresh child process of this binary.
fn mem_child(args: &Args, name: &str) -> Value {
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => return json!({ "status": "error", "error": format!("current_exe: {e}") }),
    };
    let child = std::process::Command::new(exe)
        .args([
            "--cases",
            &args.cases,
            "--threads",
            &args.threads.to_string(),
        ])
        .args(["--case", name, "--mem-pass"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::inherit())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return json!({ "status": "error", "error": format!("spawn: {e}") }),
    };
    let mut stdout = child.stdout.take().expect("piped");
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = std::io::Read::read_to_string(&mut stdout, &mut s);
        s
    });
    // Same limit as the Blender side (3600 s).
    let deadline = Instant::now() + std::time::Duration::from_secs(3600);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Ok(st),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                break Err("timeout after 3600 s".to_string());
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(20)),
            Err(e) => break Err(format!("wait: {e}")),
        }
    };
    let text = reader.join().unwrap_or_default();
    match status {
        Err(e) => json!({ "status": "error", "error": e }),
        Ok(st) => text
            .lines()
            .find_map(|l| l.strip_prefix("MEM "))
            .and_then(|j| serde_json::from_str(j).ok())
            .unwrap_or_else(|| json!({ "status": "error", "error": format!("child exit {st}") })),
    }
}

/// The case's `op_params`, with `meshforge_params` (ours only, e.g. a
/// denoised row at fewer samples against Blender's default) merged over them.
fn op_params(case: &Value) -> Value {
    let mut p = case.get("op_params").cloned().unwrap_or(json!({}));
    if let (Some(o), Some(m)) = (p.as_object_mut(), case.get("meshforge_params").and_then(Value::as_object)) {
        for (k, v) in m {
            o.insert(k.clone(), v.clone());
        }
    }
    p
}

fn prepare(case: &Value, input: &Value) -> Result<(String, Runner), String> {
    let op = case.get("op").and_then(Value::as_str).ok_or("op missing")?;
    let p = op_params(case);
    if let Some(r) = shapes::prepare(op, &p, input) {
        return r;
    }
    if let Some(r) = edit_b::prepare(op, &p) {
        return r;
    }
    if let Some(r) = modstack::prepare(op, &p) {
        return r;
    }
    if let Some(r) = modwrap::prepare(op, &p) {
        return r;
    }
    if let Some(r) = deform::prepare(op, &p) {
        return r;
    }
    if let Some(r) = rig_weights::prepare(op, case, &p) {
        return r;
    }
    if let Some(r) = mod_weld::prepare(op, &p) {
        return r;
    }
    if let Some(r) = cloth::prepare(op, &p, input) {
        return r;
    }
    if let Some(r) = normals::prepare(op, &p, input) {
        return r;
    }
    if let Some(r) = uvparity::prepare(op, &p) {
        return r;
    }
    if let Some(r) = hair::prepare(op, &p) {
        return r;
    }
    if let Some(r) = hair_cards::prepare(op, &p, input) {
        return r;
    }
    if op == "gltf_roundtrip" {
        return gltf_roundtrip(case);
    }
    if let Some(r) = anim::prepare(op, case, &p) {
        return r;
    }
    if op == "texture" {
        return texgen::prepare(&p);
    }
    if let Some(r) = edit::prepare(op, &p, input) {
        return r;
    }
    match op {
        "bake_ao" => {
            let (p2, inp) = (p.clone(), input.clone());
            Ok((
                "meshforge::bake::bake_ao (UV raster at texel centres, cosine-weighted any-hit rays on the crate BVH, scrambled Sobol per texel, extend margin; smooth normals; includes BVH build)".into(),
                Box::new(move |mut m| {
                    let (t, r) = timed(|| bake::run_bake(&mut m, &p2, &inp));
                    let img = r?;
                    let extra = bake::image_extra(&img, &p2);
                    Ok((t, m, extra))
                }),
            ))
        }
        "bake_lightmap" => {
            let (p2, inp) = (p.clone(), input.clone());
            Ok((
                "meshforge::bake::bake_lightmaps (next-event estimation to sun + point lights, cosine-weighted diffuse paths, fixed bounces, irradiance / pi without albedo; BVH build included)".into(),
                Box::new(move |mut m| {
                    let (t, r) = timed(|| bake::run_lightmap(&mut m, &p2, &inp));
                    let img = r?;
                    Ok((t, m, bake::image_extra(&img, &p2)))
                }),
            ))
        }
        "bake_curvature" => {
            let (p2, inp) = (p.clone(), input.clone());
            Ok((
                "meshforge::bake::vertex_mean_curvature (cotangent Laplacian, mixed areas) + bake_vertex_curvature (signed, interpolated, extend margin)".into(),
                Box::new(move |mut m| {
                    let (t, r) = timed(|| bake::run_curvature(&mut m, &p2, &inp));
                    let (img, scale) = r?;
                    let mut extra = bake::image_extra(&img, &p2);
                    extra["scale"] = json!(scale);
                    Ok((t, m, extra))
                }),
            ))
        }
        "bake_thickness" => {
            let (p2, inp) = (p.clone(), input.clone());
            Ok((
                "meshforge::bake::bake_thickness (cosine-weighted rays into the surface, mean capped hit distance; BVH build included)".into(),
                Box::new(move |mut m| {
                    let (t, r) = timed(|| bake::run_thickness(&mut m, &p2, &inp));
                    let img = r?;
                    Ok((t, m, bake::image_extra(&img, &p2)))
                }),
            ))
        }
        "bake_normal" => {
            let (p2, inp) = (p.clone(), input.clone());
            // The high surface is built once, untimed (Blender's is a separate object too).
            let high = bake::normal_high(&p, input)?;
            Ok((
                "meshforge::bake::bake_normal (cage rays along -n, closest hit on the high BVH, high's interpolated normal, MikkTSpace frame inverted per texel, extend margin; includes low surface, tangents and BVH build)".into(),
                Box::new(move |mut m| {
                    let (t, r) = timed(|| bake::run_normal(&mut m, &p2, &inp, &high));
                    let r = r?;
                    Ok((t, m, bake::normal_extra(&r, &p2)))
                }),
            ))
        }
        "extrude_faces" => {
            let fs = p.get("face_set").ok_or("face_set missing")?;
            if fs.get("rule").and_then(Value::as_str) != Some("block") {
                return Err("only face_set.rule = block is supported".into());
            }
            let n = u(input.get("params").unwrap_or(&json!({})), "n")?;
            let (i0, i1, j0, j1) = (
                u(fs, "i_min")?,
                u(fs, "i_max")?,
                u(fs, "j_min")?,
                u(fs, "j_max")?,
            );
            let faces: Vec<FaceId> = (j0..j1)
                .flat_map(|j| (i0..i1).map(move |i| FaceId::new(j * n + i)))
                .collect();
            let d = f(&p, "distance", 0.2) as f32;
            Ok((
                "meshforge::ops::extrude_faces".into(),
                Box::new(move |mut m| {
                    let (t, r) = timed(|| extrude_faces(&mut m, &faces, d));
                    r.map_err(|e| e.to_string())?;
                    Ok((t, m, json!({})))
                }),
            ))
        }
        "subdivide_cc" => {
            if p.get("limit_surface").and_then(Value::as_bool) == Some(true) {
                return Err("limit_surface = true is not supported".into());
            }
            let levels = u(&p, "levels")?;
            Ok((
                "meshforge::ops::subdivide_catmull_clark".into(),
                Box::new(move |mut m| {
                    let (t, _) = timed(|| subdivide_catmull_clark(&mut m, levels));
                    Ok((t, m, json!({})))
                }),
            ))
        }
        "mirror" => {
            let axis = match p.get("axis").and_then(Value::as_str).unwrap_or("x") {
                "x" => Axis::X,
                "y" => Axis::Y,
                "z" => Axis::Z,
                a => return Err(format!("bad axis {a}")),
            };
            let origin = p
                .get("plane_origin")
                .and_then(Value::as_array)
                .and_then(|a| a.get(axis.index()))
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as f32;
            let opts = MirrorOptions {
                axis,
                origin,
                merge: p.get("merge").and_then(Value::as_bool).unwrap_or(true),
                merge_distance: f(&p, "merge_distance", 0.001) as f32,
                bone_map: None,
            };
            Ok((
                "meshforge::ops::mirror".into(),
                Box::new(move |mut m| {
                    let (t, _) = timed(|| mirror(&mut m, &opts));
                    Ok((t, m, json!({})))
                }),
            ))
        }
        "bevel" => {
            let es = p.get("edge_set").ok_or("edge_set missing")?;
            if p.get("target").and_then(Value::as_str).unwrap_or("edges") != "edges"
                || es.get("rule").and_then(Value::as_str) != Some("sharper_than_deg")
            {
                return Err(
                    "only target=edges with edge_set.rule=sharper_than_deg is supported".into(),
                );
            }
            let deg = f(es, "deg", 30.0) as f32;
            let w = f(&p, "offset", 0.02) as f32;
            let seg = u(&p, "segments")?;
            let profile = f(&p, "profile", 0.5) as f32;
            let opts = BevelOptions {
                clamp_overlap: p.get("clamp").and_then(Value::as_bool).unwrap_or(true),
                ..Default::default()
            };
            Ok((
                "meshforge::ops::edges_by_angle + meshforge::ops::bevel_edges".into(),
                Box::new(move |mut m| {
                    let (t, r) = timed(|| {
                        let e = edges_by_angle(&m, deg);
                        bevel_edges(&mut m, &e, w, seg, profile, &opts).map(|r| (e.len(), r))
                    });
                    let (n, r) = r.map_err(|e| e.to_string())?;
                    Ok((
                        t,
                        m,
                        json!({ "bevelled_edges": n, "clamp_factor": r.clamp_factor }),
                    ))
                }),
            ))
        }
        "merge_by_distance" => {
            let d = f(&p, "distance", 1e-4) as f32;
            Ok((
                "meshforge::ops::merge_by_distance".into(),
                Box::new(move |mut m| {
                    let (t, _) = timed(|| merge_by_distance(&mut m, d));
                    Ok((t, m, json!({})))
                }),
            ))
        }
        "vertex_normals" => {
            // Timed: a full recompute of face + vertex normals from a plain
            // Mesh, the no-cache `vertex_normals` (nothing built beforehand,
            // nothing kept between calls).
            //
            // `extra.repeated_edits` times the cached path for repeated edits
            // of one mesh: Blender keeps one mesh (with its face/corner arrays
            // and runtime caches) across all repeats and only tags positions
            // dirty; likewise the position-independent topology index
            // (`NormalTopology`, built from connectivity only) is built once,
            // untimed, and reused. Every repeat's input is a fresh copy of the
            // same base mesh, so the topology is identical (checked). `extra`
            // also reports the index build and a recompute with a freshly
            // built index. All `extra` statistics are over all calls but the
            // first.
            let state: std::cell::RefCell<(Option<NormalTopology>, [Vec<f64>; 3])> =
                Default::default();
            Ok((
                "meshforge::ops::vertex_normals (face + angle-weighted vertex normals; no cache, one call from a plain Mesh)".into(),
                Box::new(move |m| {
                    // The timed call first, so the extra measurements below
                    // do not warm its caches.
                    let (t, n) = timed(|| vertex_normals(black_box(&m)));
                    black_box(n);
                    let mut st = state.borrow_mut();
                    if st.0.is_none() {
                        st.0 = Some(NormalTopology::new(&m));
                    }
                    let topo = st.0.as_ref().expect("set above");
                    let (t_cached, n) = timed(|| topo.vertex_normals(black_box(&m)));
                    black_box(n);
                    let (t_build, fresh) = timed(|| NormalTopology::new(black_box(&m)));
                    if st.0.as_ref() != Some(&fresh) {
                        return Err("topology changed between repeats".into());
                    }
                    let (t_fresh, n) = timed(|| fresh.vertex_normals(black_box(&m)));
                    black_box(n);
                    st.1[0].push(t_cached);
                    st.1[1].push(t_build);
                    st.1[2].push(t_fresh);
                    let tail = |v: &[f64]| if v.len() > 1 { v[1..].to_vec() } else { v.to_vec() };
                    let mut cached = stats(&tail(&st.1[0]));
                    cached["impl"] = json!("meshforge::ops::NormalTopology::vertex_normals (topology index built once, untimed, reused)");
                    let extra = json!({
                        "repeated_edits": cached,
                        "topology_build_median_ms": stats(&tail(&st.1[1]))["median_ms"],
                        "fresh_index_median_ms": stats(&tail(&st.1[2]))["median_ms"],
                    });
                    Ok((t, m, extra))
                }),
            ))
        }
        "gltf_export" => {
            if p.get("uvs").and_then(Value::as_bool) == Some(true) {
                return Err("uvs = true is not supported by this case".into());
            }
            Ok((
                "meshforge::io::gltf::export_glb + write".into(),
                Box::new(move |m| {
                    // The input mesh has no UV or material layers: the export
                    // writes positions, normals and indices only.
                    let scene = Scene::from_mesh("grid", m);
                    let path = std::env::temp_dir()
                        .join(format!("meshforge-bench-{}.glb", std::process::id()));
                    let (t, r) = timed(|| -> Result<usize, String> {
                        let bytes = export_glb(&scene).map_err(|e| e.to_string())?;
                        std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
                        Ok(bytes.len())
                    });
                    let len = r?;
                    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
                    let _ = std::fs::remove_file(&path);
                    let (gv, gt) = glb_counts(&bytes)?;
                    let m = scene.objects.into_iter().next().expect("one object").mesh;
                    Ok((
                        t,
                        m,
                        json!({ "glb_bytes": len, "glb_vertices": gv, "glb_triangles": gt }),
                    ))
                }),
            ))
        }
        "decimate" => {
            // Collapse decimation to `ratio` of the triangles. The output is
            // all triangles (Blender side: use_collapse_triangulate = True).
            if p.get("method")
                .and_then(Value::as_str)
                .unwrap_or("collapse")
                != "collapse"
            {
                return Err("only method = collapse is supported".into());
            }
            let ratio = f(&p, "ratio", 0.5) as f32;
            let guard = p
                .get("hausdorff_guard")
                .and_then(Value::as_bool)
                .unwrap_or(DecimateOptions::default().hausdorff_guard);
            Ok((
                if guard {
                    "meshforge::ops::decimate (QEM edge collapse, Hausdorff guard)".into()
                } else {
                    "meshforge::ops::decimate (QEM edge collapse)".into()
                },
                Box::new(move |mut m| {
                    let opts = DecimateOptions {
                        hausdorff_guard: guard,
                        ..DecimateOptions::default()
                    };
                    let (t, r) = timed(|| decimate(&mut m, DecimateTarget::Ratio(ratio), &opts));
                    let r = r.map_err(|e| e.to_string())?;
                    let extra = json!({
                        "triangles_before": r.triangles_before,
                        "triangles_after": r.triangles_after,
                        "target_triangles": r.target_triangles,
                        "max_error_rel": r.max_error,
                    });
                    Ok((t, m, extra))
                }),
            ))
        }
        "uv_project_pack" => {
            let opts = meshforge::uv::UnwrapOptions {
                charts: meshforge::uv::ChartMode::Project,
                margin: f(&p, "margin", 0.001) as f32,
                angle_limit_deg: f(&p, "angle_limit_deg", 66.0) as f32,
                area_weight: f(&p, "area_weight", 0.0) as f32,
                ..Default::default()
            };
            Ok((
                "meshforge::uv::unwrap (project charts: normal-direction groups, orthographic projection; skyline raster packing, or a bounding-rectangle skyline from 128 charts on)".into(),
                Box::new(move |mut m| {
                    let (t, r) = timed(|| meshforge::uv::unwrap(&mut m, &opts));
                    let r = r.map_err(|e| e.to_string())?;
                    let q = meshforge::uv::measure(&m, &opts.layer).ok_or("no uv layer")?;
                    let extra = json!({
                        "charts": r.charts, "flipped": q.flipped, "l2_stretch": q.l2_stretch,
                        "max_stretch": q.max_stretch, "pack_efficiency": q.pack_efficiency,
                    });
                    Ok((t, m, extra))
                }),
            ))
        }
        "uv_unwrap_pack" => {
            let quality = match p.get("quality").and_then(Value::as_str) {
                None | Some("standard") => meshforge::uv::UvQuality::Standard,
                Some("high") => meshforge::uv::UvQuality::High,
                Some(q) => return Err(format!("uv_unwrap_pack: unknown quality {q:?}")),
            };
            let opts = meshforge::uv::UnwrapOptions {
                margin: f(&p, "margin", 0.001) as f32,
                quality,
                ..Default::default()
            };
            Ok((
                format!(
                    "meshforge::uv::unwrap (auto charts, quality {}, skyline raster packing)",
                    if quality == meshforge::uv::UvQuality::High {
                        "high: LSCM + ARAP on every chart"
                    } else {
                        "standard: sharp-edge cuts, ARAP where LSCM stretches"
                    }
                ),
                Box::new(move |mut m| {
                    let (t, r) = timed(|| meshforge::uv::unwrap(&mut m, &opts));
                    let r = r.map_err(|e| e.to_string())?;
                    let q = meshforge::uv::measure(&m, &opts.layer).ok_or("no uv layer")?;
                    let extra = json!({
                        "charts": r.charts, "flipped": q.flipped, "l2_stretch": q.l2_stretch,
                        "max_stretch": q.max_stretch, "pack_efficiency": q.pack_efficiency,
                    });
                    Ok((t, m, extra))
                }),
            ))
        }
        "boolean" => {
            let mode = match p
                .get("operation")
                .and_then(Value::as_str)
                .unwrap_or("union")
            {
                "union" => BooleanOp::Union,
                "difference" => BooleanOp::Difference,
                "intersection" => BooleanOp::Intersection,
                o => return Err(format!("bad boolean operation {o}")),
            };
            // B is built once, untimed (Blender also builds its cutter object
            // before timing the modifier).
            let b = gen_input_b(input)?.mesh()?;
            let b_counts = counts(&b);
            Ok((
                format!("meshforge::ops::boolean ({})", mode.as_str()),
                Box::new(move |m| {
                    let (t, r) =
                        timed(|| boolean_with_report(&m, &b, mode, &BooleanOptions::default()));
                    let r = r.map_err(|e| e.to_string())?;
                    let out = r.mesh;
                    // Blender triangulates differently, so the comparison is
                    // closedness + volume, not counts.
                    let extra = json!({
                        "input_b_counts": b_counts,
                        "closed": out.boundary_loops().is_empty() && out.validate().is_ok(),
                        "volume": signed_volume(&out),
                        "input_volume_a": signed_volume(&m),
                        "input_volume_b": signed_volume(&b),
                        "warnings": r.warnings,
                        "new_points": r.stats.new_points,
                        "split_triangles": r.stats.split_triangles,
                    });
                    Ok((t, out, extra))
                }),
            ))
        }
        o => Err(format!("unknown op {o}")),
    }
}

/// Signed volume (divergence theorem over the triangulated faces, f64).
fn signed_volume(m: &Mesh) -> f64 {
    let p = m.positions();
    m.to_triangles()
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|v| p[v as usize].map(|x| x as f64));
            (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                + a[2] * (b[0] * c[1] - b[1] * c[0]))
                / 6.0
        })
        .sum()
}

/// Vertex and triangle counts read back from a .glb's JSON chunk.
fn glb_counts(b: &[u8]) -> Result<(u64, u64), String> {
    if b.len() < 20 || &b[0..4] != b"glTF" {
        return Err("not a glb".into());
    }
    let len = u32::from_le_bytes([b[12], b[13], b[14], b[15]]) as usize;
    let doc: Value = serde_json::from_slice(&b[20..20 + len]).map_err(|e| e.to_string())?;
    let acc = doc["accessors"].as_array().ok_or("no accessors")?;
    let (mut v, mut t) = (0, 0);
    for mesh in doc["meshes"].as_array().into_iter().flatten() {
        for prim in mesh["primitives"].as_array().into_iter().flatten() {
            if let Some(i) = prim["attributes"]["POSITION"].as_u64() {
                v += acc[i as usize]["count"].as_u64().unwrap_or(0);
            }
            if let Some(i) = prim["indices"].as_u64() {
                t += acc[i as usize]["count"].as_u64().unwrap_or(0) / 3;
            }
        }
    }
    Ok((v, t))
}

// ---------------------------------------------------------------------------
// Driver
// ---------------------------------------------------------------------------

fn stats(t: &[f64]) -> Value {
    let n = t.len();
    let mut s = t.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    let median = if n % 2 == 1 {
        s[n / 2]
    } else {
        0.5 * (s[n / 2 - 1] + s[n / 2])
    };
    let mean = s.iter().sum::<f64>() / n as f64;
    let stdev = if n > 1 {
        (s.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1) as f64).sqrt()
    } else {
        0.0
    };
    json!({ "min_ms": s[0], "median_ms": median, "mean_ms": mean, "stdev_ms": stdev })
}

/// Writes the result of a case (untimed, after the last repeat) for
/// `bench-quality`: `<case>.mfbq`, the input as `<case>.input.mfbq` (not for
/// `obj_file` inputs, which `bench-quality` reads from the repository), and
/// for `gltf_export` the .glb. The UV cases do not change geometry, so only
/// their topology and UVs are written. `vertex_normals` and `gltf_export`
/// recompute their (deterministic) output from the result mesh with the
/// function that was timed.
fn dump_case(
    dir: &std::path::Path,
    case: &Value,
    base: &Mesh,
    out: &Mesh,
    extra: &Value,
) -> Result<(), String> {
    let name = case["name"].as_str().unwrap_or("?");
    let op = case["op"].as_str().unwrap_or("?");
    let io = |e: std::io::Error| format!("{}: {e}", dir.display());
    std::fs::create_dir_all(dir).map_err(io)?;
    if op == "texture" {
        let _ = (base, out, extra);
        return texgen::dump(dir, name, case.get("op_params").unwrap_or(&json!({})));
    }
    if !matches!(
        case["input"]["generator"].as_str(),
        Some("obj_file") | Some("none")
    ) {
        // param_set inputs carry their artist UVs (the relax and pin cases
        // start from them).
        let uvs = base
            .attr(meshforge::attr::AttrDomain::Corner, meshforge::attr::UV0)
            .map(|_| meshforge::attr::UV0);
        MeshFile::from_mesh(base, None, uvs)
            .write(&dir.join(format!("{name}.input.mfbq")))
            .map_err(io)?;
    }
    if op == "uv_pin_reunwrap" {
        // The pinned corners, for bench-quality: (face, corner in face).
        let pin = base
            .attr(
                meshforge::attr::AttrDomain::Corner,
                &meshforge::uv::pin_layer(meshforge::attr::UV0),
            )
            .and_then(|a| a.as_i32())
            .ok_or("uv_pin_reunwrap: no pins on the input")?;
        let mut pinned = Vec::new();
        for (fi, f) in base.faces().enumerate() {
            for (k, h) in base.face_halfedges(f).enumerate() {
                if pin[h.index()] != 0 {
                    pinned.push([fi, k]);
                }
            }
        }
        std::fs::write(
            dir.join(format!("{name}.pins.json")),
            serde_json::to_string(&json!({ "corners": pinned })).map_err(|e| e.to_string())?,
        )
        .map_err(io)?;
    }
    let file = match op {
        "vertex_normals" => MeshFile::from_mesh(out, Some(&vertex_normals(out)), None),
        o if normals::CORNER_OPS.contains(&o) => {
            MeshFile::from_mesh(out, None, None).with_corner_normals(out, meshforge::attr::NORMAL)
        }
        "uv_lightmap_pack" => MeshFile::from_mesh(out, None, Some("uv1")).without_positions(),
        "uv_unwrap_pack" | "uv_project_pack" | "uv_seams_unwrap" | "uv_pin_reunwrap"
        | "uv_relax" | "uv_align_rotation" | "uv_texel_equalise"
        | "uv_udim_pack" => {
            MeshFile::from_mesh(out, None, Some(meshforge::attr::UV0)).without_positions()
        }
        _ => MeshFile::from_mesh(out, None, None),
    };
    file.write(&dir.join(format!("{name}.mfbq"))).map_err(io)?;
    if op == "gltf_export" {
        let bytes =
            export_glb(&Scene::from_mesh("grid", out.clone())).map_err(|e| e.to_string())?;
        if extra["glb_bytes"].as_u64() != Some(bytes.len() as u64) {
            return Err("gltf_export: re-export differs in size from the timed export".into());
        }
        std::fs::write(dir.join(format!("{name}.glb")), bytes).map_err(io)?;
    }
    if hair::OPS.contains(&op) {
        hair::dump(dir, name, op)?;
    }
    if op == "hair_cards_bake" {
        hair_cards::dump(dir, name)?;
    }
    if op == "gltf_roundtrip" {
        // The input file and the last repeat's output file.
        std::fs::copy(
            roundtrip_input(case)?,
            dir.join(format!("{name}.input.glb")),
        )
        .map_err(io)?;
        std::fs::copy(roundtrip_output(), dir.join(format!("{name}.glb"))).map_err(io)?;
    }
    if anim::OPS.contains(&op) {
        anim::dump(dir, case)?;
    }
    if rig_weights::OPS.contains(&op) {
        rig_weights::dump(dir, name, out)?;
    }
    if op == "stl_export" {
        let bytes = shapes::stl_export_bytes(out)?;
        if extra["stl_bytes"].as_u64() != Some(bytes.len() as u64) {
            return Err("stl_export: re-export differs in size from the timed export".into());
        }
        std::fs::write(dir.join(format!("{name}.stl")), bytes).map_err(io)?;
    }
    if op == "cloth" {
        for (k, c) in cloth::colliders(&case["op_params"])?.iter().enumerate() {
            MeshFile::from_mesh(c, None, None)
                .write(&dir.join(format!("{name}.collider{k}.mfbq")))
                .map_err(io)?;
        }
        if let Some(r) = cloth::converged(case, base)? {
            MeshFile::from_mesh(&r, None, None)
                .write(&dir.join(format!("{name}.reference.mfbq")))
                .map_err(io)?;
        }
        // The last frames, for bench-quality's mean crossing count (an
        // untimed re-run: it must end where the timed run did).
        let t = cloth::tail(case, base)?;
        if t.last().map(|l| l.as_slice()) != Some(out.positions()) {
            return Err("cloth: the tail re-run differs from the timed run".into());
        }
        meshforge_bench::tailfile::write(&dir.join(format!("{name}.tail.f32")), &t).map_err(io)?;
    }
    if op == "bake_ao" {
        // Deterministic: the untimed re-bake equals the timed one.
        let mut m = base.clone();
        let p = op_params(case);
        let img = bake::run_bake(&mut m, &p, &case["input"])?;
        if img.baked_texels() as u64 != extra["baked_texels"].as_u64().unwrap_or(0) {
            return Err("bake_ao: re-bake differs from the timed bake".into());
        }
        std::fs::write(dir.join(format!("{name}.png")), img.to_png(16).map_err(|e| e.to_string())?).map_err(io)?;
        bake::write_raw(&dir.join(format!("{name}.f32")), &img).map_err(io)?;
    }
    if op == "bake_curvature" || op == "bake_thickness" || op == "bake_lightmap" {
        let mut m = base.clone();
        let p = op_params(case);
        let img = if op == "bake_curvature" {
            bake::run_curvature(&mut m, &p, &case["input"])?.0
        } else if op == "bake_lightmap" {
            bake::run_lightmap(&mut m, &p, &case["input"])?
        } else {
            bake::run_thickness(&mut m, &p, &case["input"])?
        };
        std::fs::write(dir.join(format!("{name}.png")), img.to_png(16).map_err(|e| e.to_string())?).map_err(io)?;
        bake::write_raw(&dir.join(format!("{name}.f32")), &img).map_err(io)?;
    }
    if op == "bake_normal" {
        let mut m = base.clone();
        let p = op_params(case);
        let high = bake::normal_high(&p, &case["input"])?;
        let r = bake::run_normal(&mut m, &p, &case["input"], &high)?;
        if r.misses as u64 != extra["misses"].as_u64().unwrap_or(u64::MAX) {
            return Err("bake_normal: re-bake differs from the timed bake".into());
        }
        std::fs::write(dir.join(format!("{name}.png")), r.normal.to_png(16).map_err(|e| e.to_string())?).map_err(io)?;
        bake::write_raw(&dir.join(format!("{name}.f32")), &r.normal).map_err(io)?;
    }
    // Reference surface (0.3.0 cases with quality.reference), untimed.
    if let Some(r) = shapes::reference(case, base)? {
        MeshFile::from_mesh(&r, None, None)
            .write(&dir.join(format!("{name}.reference.mfbq")))
            .map_err(io)?;
    }
    Ok(())
}

/// The input file of a `gltf_roundtrip` case: `$MESHFORGE_BENCH_INPUTS/<case>.glb`.
pub(crate) fn roundtrip_input(case: &Value) -> Result<std::path::PathBuf, String> {
    let dir = std::env::var("MESHFORGE_BENCH_INPUTS").map_err(|_| {
        "MESHFORGE_BENCH_INPUTS is not set: run meshforge-bench --write-inputs DIR first (run_farm.sh does)"
            .to_string()
    })?;
    let p =
        std::path::Path::new(&dir).join(format!("{}.glb", case["name"].as_str().unwrap_or("?")));
    if !p.exists() {
        return Err(format!(
            "{} not found (meshforge-bench --write-inputs)",
            p.display()
        ));
    }
    Ok(p)
}

pub(crate) fn roundtrip_output() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("meshforge-bench-rt-{}.glb", std::process::id()))
}

/// `gltf_roundtrip`: read the file, import geometry, materials and images,
/// export a GLB with them, write it (all timed, like Blender's import +
/// export operators).
fn gltf_roundtrip(case: &Value) -> Result<(String, Runner), String> {
    use meshforge::io::gltf;
    let path = roundtrip_input(case)?;
    let sha = meshforge_bench::sha256::hex(&std::fs::read(&path).map_err(|e| e.to_string())?);
    let out = roundtrip_output();
    Ok((
        "std::fs::read + io::gltf::import_with + read_material_set + export_glb_with (materials, images) + std::fs::write".into(),
        Box::new(move |_| {
            let (t, r) = timed(|| -> Result<_, String> {
                let b = std::fs::read(&path).map_err(|e| e.to_string())?;
                let (scene, _) = gltf::import_with(&b, &gltf::ImportOptions::default(), None)
                    .map_err(|e| e.to_string())?;
                let set = gltf::read_material_set(&b, None).map_err(|e| e.to_string())?;
                let nimg = set.images.len();
                let nmat = set.materials.len();
                let glb = gltf::export_glb_with(
                    &scene,
                    &gltf::ExportOptions {
                        normals: gltf::ExportNormals::Keep,
                        materials: set.materials,
                        images: set.images,
                        ..Default::default()
                    },
                )
                .map_err(|e| e.to_string())?;
                std::fs::write(&out, &glb).map_err(|e| e.to_string())?;
                Ok((scene, glb.len(), nimg, nmat))
            });
            let (mut scene, len, nimg, nmat) = r?;
            if scene.objects.len() != 1 {
                return Err(format!("expected 1 object, got {}", scene.objects.len()));
            }
            let m = scene.objects.swap_remove(0).mesh;
            Ok((
                t,
                m,
                json!({ "input_sha256": sha, "glb_bytes": len, "images": nimg, "materials": nmat }),
            ))
        }),
    ))
}

fn run_case(
    case: &Value,
    threads: usize,
    warmup: usize,
    repeat: usize,
    mesh_out: Option<&std::path::Path>,
) -> Value {
    let name = case["name"].as_str().unwrap_or("?").to_string();
    let op = case["op"].as_str().unwrap_or("?").to_string();
    let mut res = json!({
        "name": name, "op": op, "threads": threads, "warmup": warmup, "repeat": repeat,
        "impl_variant": "default",
    });
    let out = (|| -> Result<(), String> {
        let input = case.get("input").ok_or("input missing")?;
        let t0 = Instant::now();
        let gen = gen_input(input)?;
        let base = if input["generator"].as_str() == Some("none") {
            Mesh::new()
        } else {
            gen.mesh()?
        };
        res["setup_ms"] = json!(t0.elapsed().as_secs_f64() * 1000.0);
        res["input_counts"] = counts(&base);
        let (impl_name, runner) = prepare(case, input)?;
        res["impl"] = json!(impl_name);
        let mut times = Vec::with_capacity(repeat);
        let mut last = None;
        for i in 0..warmup + repeat {
            let m = base.clone();
            let (t, out, extra) = runner(m)?;
            if i >= warmup {
                times.push(t);
            }
            last = Some((out, extra));
        }
        let (out, extra) = last.ok_or("warmup + repeat is 0")?;
        if let Some(dir) = mesh_out {
            dump_case(dir, case, &base, &out, &extra)?;
        }
        let oc = extra
            .get("output_counts")
            .cloned()
            .unwrap_or_else(|| counts(&out));
        if let Some(e) = case.get("expect") {
            res["expect_match"] = json!(["verts", "edges", "faces"]
                .iter()
                .all(|k| e.get(k).is_none() || e.get(k) == oc.get(k)));
        }
        // Boolean cases: closed output and volume within tolerance (counts
        // depend on triangulation, so they are not compared).
        if let (Some(e), Some(v)) = (
            case.get("expect"),
            extra.get("volume").and_then(Value::as_f64),
        ) {
            let closed_ok = e.get("closed").is_none() || e.get("closed") == extra.get("closed");
            let vol_ok = match e.get("volume").and_then(Value::as_f64) {
                Some(x) => (v - x).abs() <= f(e, "volume_rel_tol", 1e-3) * x.abs(),
                None => true,
            };
            res["expect_match"] = json!(closed_ok && vol_ok);
        }
        res["output_counts"] = oc;
        if let Some(b) = case.get("board") {
            res["board"] = b.clone();
        }
        if let Some(b) = case.get("board_note") {
            res["board_note"] = b.clone();
        }
        // Ours' effective denoise setting: compare.py brackets a denoised row by it.
        if let Some(d) = op_params(case).get("denoise") {
            res["denoise"] = d.clone();
        }
        if let Some(tol) = case.get("count_tolerance") {
            res["count_tolerance"] = tol.clone();
        }
        if repeat > 0 {
            for (k, v) in stats(&times).as_object().expect("object") {
                res[k] = v.clone();
            }
        }
        res["times_ms"] = json!(times);
        res["extra"] = extra;
        Ok(())
    })();
    match out {
        Ok(()) => res["status"] = json!("ok"),
        Err(e) => {
            res["status"] = json!("error");
            res["error"] = json!(e);
        }
    }
    res
}

fn hostname() -> String {
    std::process::Command::new("hostname")
        .arg("-s")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into())
}

fn git_sha() -> Option<String> {
    std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// UTC now as `YYYY-MM-DDTHH:MM:SS+00:00`.
fn timestamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    // Civil date from days since 1970-01-01 (proleptic Gregorian).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}+00:00",
        rem / 3600,
        (rem / 60) % 60,
        rem % 60
    )
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    // The CLI's allocator policy (crates/meshforge-cli/src/alloc.rs, the
    // same file), in the timing process and the memory-pass child alike.
    let allocator = json!(alloc::configure("MESHFORGE_BENCH_RETAIN"));
    let cases_dir = std::path::Path::new(&args.cases)
        .canonicalize()
        .ok()
        .and_then(|p| p.parent().and_then(|d| d.parent()).map(|d| d.to_path_buf()));
    let _ = REPO_ROOT.set(cases_dir.unwrap_or_default());
    let bytes = match std::fs::read(&args.cases) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("{}: {e}", args.cases);
            return ExitCode::from(2);
        }
    };
    let doc: Value = match serde_json::from_slice(&bytes) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{}: {e}", args.cases);
            return ExitCode::from(2);
        }
    };
    let all: Vec<Value> = doc["cases"].as_array().cloned().unwrap_or_default();
    let planned = |c: &Value| c["status"].as_str() == Some("planned");
    // "reference" cases (converged references) run only when named with --case.
    let reference = |c: &Value| c["status"].as_str() == Some("reference");
    let mut selected: Vec<&Value> = Vec::new();
    if args.case.is_empty() {
        selected.extend(all.iter().filter(|c| !planned(c) && !reference(c)));
    } else {
        for name in &args.case {
            match all.iter().find(|c| c["name"].as_str() == Some(name)) {
                None => {
                    eprintln!("unknown case: {name}");
                    return ExitCode::from(2);
                }
                Some(c) if planned(c) => println!("SKIP {name} (planned)"),
                Some(c) => selected.push(c),
            }
        }
    }
    let warmup = args
        .warmup
        .or(doc["defaults"]["warmup"].as_u64().map(|x| x as usize))
        .unwrap_or(1);
    let repeat = args
        .repeat
        .or(doc["defaults"]["repeat"].as_u64().map(|x| x as usize))
        .unwrap_or(5);
    let pool = match rayon::ThreadPoolBuilder::new()
        .num_threads(args.threads)
        .build()
    {
        Ok(p) => p,
        Err(e) => {
            eprintln!("thread pool: {e}");
            return ExitCode::from(2);
        }
    };

    if let Some(dir) = &args.write_inputs {
        if let Err(e) = std::fs::create_dir_all(dir) {
            eprintln!("{dir}: {e}");
            return ExitCode::from(2);
        }
        let mut weights_written = std::collections::BTreeSet::new();
        for c in &selected {
            if c["input"]["generator"].as_str() == Some("weights_body") {
                let p = &c["input"]["params"];
                let file = rig_weights::input_name(p);
                if weights_written.insert(file) {
                    let root = REPO_ROOT.get().cloned().unwrap_or_default();
                    match rig_weights::write_input(&root, std::path::Path::new(dir), p) {
                        Ok(f) => println!("INPUT {f}"),
                        Err(e) => {
                            eprintln!("{}: {e}", c["name"].as_str().unwrap_or("?"));
                            return ExitCode::from(2);
                        }
                    }
                }
                continue;
            }
            if c["op"].as_str() == Some("hair_cards_bake") {
                let name = c["name"].as_str().unwrap_or("?");
                match hair_cards::input_strands(c) {
                    Ok(None) => {}
                    Ok(Some(b)) => {
                        let path = std::path::Path::new(dir).join(format!("{name}.strands"));
                        if let Err(e) = std::fs::write(&path, &b) {
                            eprintln!("{}: {e}", path.display());
                            return ExitCode::from(2);
                        }
                        println!("INPUT {name}.strands {} strands", b.len() / 4);
                    }
                    Err(e) => {
                        eprintln!("{name}: {e}");
                        return ExitCode::from(2);
                    }
                }
            }
            let made = if c["op"].as_str() == Some("hair_cards_bake") {
                hair_cards::input_glb(c)
            } else if c["input"]["generator"].as_str() == Some("pbr_glb") {
                meshforge_bench::pbr::pbr_glb(&c["input"]["params"])
            } else if c["input"]["generator"].as_str() == Some("anim_glb") {
                anim::anim_glb(&c["input"]["params"])
            } else {
                continue;
            };
            let name = c["name"].as_str().unwrap_or("?");
            let path = std::path::Path::new(dir).join(format!("{name}.glb"));
            match made {
                Ok(b) => {
                    if let Err(e) = std::fs::write(&path, &b) {
                        eprintln!("{}: {e}", path.display());
                        return ExitCode::from(2);
                    }
                    println!(
                        "INPUT {name} {} bytes sha256 {}",
                        b.len(),
                        meshforge_bench::sha256::hex(&b)
                    );
                }
                Err(e) => {
                    eprintln!("{name}: {e}");
                    return ExitCode::from(2);
                }
            }
        }
        return ExitCode::SUCCESS;
    }

    if args.mem_pass {
        for c in &selected {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| mem_pass(c, &pool)))
                .unwrap_or_else(|_| json!({ "status": "error", "error": "panic" }));
            println!("MEM {r}");
        }
        return ExitCode::SUCCESS;
    }

    let mut results = Vec::new();
    let mut failed = false;
    for c in selected {
        // A case may set its own warmup/repeat (long cloth cases); the
        // command line still wins.
        let per = |k: &str| c.get(k).and_then(Value::as_u64).map(|x| x as usize);
        let warmup = args.warmup.or(per("warmup")).unwrap_or(warmup);
        let repeat = args.repeat.or(per("repeat")).unwrap_or(repeat);
        let r = pool.install(|| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                // Optional per-case caps (expensive rows such as converged bake references).
                let cap = |k: &str, v: usize| c[k].as_u64().map_or(v, |m| v.min(m as usize));
                run_case(
                    c,
                    args.threads,
                    cap("max_warmup", warmup),
                    cap("max_repeat", repeat),
                    args.mesh_out.as_deref().map(std::path::Path::new),
                )
            }))
        });
        let r = r.unwrap_or_else(|_| {
            json!({ "name": c["name"], "op": c["op"], "status": "error", "error": "panic",
                    "threads": args.threads, "warmup": warmup, "repeat": repeat })
        });
        if r["status"] != "ok" {
            failed = true;
        }
        let ms = r.get("median_ms").and_then(Value::as_f64);
        println!(
            "RESULT {} {} median_ms={} counts={}",
            r["name"].as_str().unwrap_or("?"),
            r["status"].as_str().unwrap_or("?"),
            ms.map(|x| format!("{x:.3}")).unwrap_or("-".into()),
            r.get("output_counts").cloned().unwrap_or(Value::Null)
        );
        results.push(r);
    }
    // Peak memory: untimed, after every case is timed, one fresh process per case.
    if std::env::var("MESHFORGE_BENCH_MEM").as_deref() != Ok("0") {
        for r in results.iter_mut().filter(|r| r["status"] == "ok") {
            let name = r["name"].as_str().unwrap_or("?").to_string();
            let m = mem_child(&args, &name);
            println!("MEMORY {name} {m}");
            r["mem"] = m;
        }
    }

    let version = match git_sha() {
        Some(s) => format!("{}+{s}", env!("CARGO_PKG_VERSION")),
        None => env!("CARGO_PKG_VERSION").to_string(),
    };
    let out = json!({
        "schema": SCHEMA,
        "tool": "meshforge",
        "tool_version": version,
        "node": hostname(),
        "threads": args.threads,
        "cases_sha256": meshforge_bench::sha256::hex(&bytes),
        "timestamp": timestamp(),
        "startup_ms": null,
        "allocator": allocator,
        "cases": results,
    });
    let text = serde_json::to_string_pretty(&out).expect("serialisable");
    if let Err(e) = std::fs::write(&args.out, text + "\n") {
        eprintln!("{}: {e}", args.out);
        return ExitCode::from(1);
    }
    if failed {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}
