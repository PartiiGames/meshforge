//! Decimation quality: meshforge vs Blender's Collapse decimate (and, for
//! the hlab samples, vs hlab's own shipped LOD tiers).
//!
//! ```sh
//! cargo run --release -p meshforge-bench --bin decimate-quality -- \
//!   --blender /Applications/Blender.app/Contents/MacOS/Blender --work /tmp/dq \
//!   [--only sphere,body,hlab] [--samples 100000] [--threads 4] [--json out.json]
//! ```
//!
//! For every input it writes `input.glb` into the work directory, runs
//! `bench-blender/decimate_quality.py` in headless Blender (`-b`, never a
//! window) to decimate it, reads Blender's .glb back, decimates the same input
//! with meshforge to Blender's exact triangle count, and measures both against
//! the input with `meshforge::ops::decimate::quality::compare`. Files are
//! deleted afterwards. Nothing is rendered.
//!
//! The CC0 MakeHuman body is nude: it is only ever written together with its
//! base layer (`shorts.obj`, `top.obj`) in the same file, and only the body
//! object is decimated and measured. hlab samples (all rights reserved) are
//! read from the git-ignored `testdata/hlab/` and only temporary files are
//! written.

use meshforge::attr::AttrDomain;
use meshforge::io::gltf::{export_glb, import_with, ImportOptions};
use meshforge::io::obj::import_obj;
use meshforge::ops::decimate::quality::{compare, QualityOptions, QualityReport};
use meshforge::ops::{decimate, DecimateOptions, DecimateTarget};
use meshforge::{Influence, Mesh, Scene, Skeleton};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

struct Case {
    name: String,
    /// The scene written for Blender; `object` is the one decimated.
    scene: Scene,
    object: String,
    /// Triangle targets as ratios of the input, or absolute (hlab tiers).
    targets: Vec<Target>,
}

#[derive(Clone)]
enum Target {
    Ratio(f32),
    /// `(tier name, triangles, the tier's own mesh)`.
    Tier(String, usize, Box<Mesh>),
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn obj(path: &Path) -> Mesh {
    let b = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    import_obj(&b).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn noisy(mut m: Mesh, amp: f32) -> Mesh {
    let mut s = 12345u32;
    for p in m.positions_mut() {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        let r = 1.0 + amp * ((s % 2001) as f32 / 1000.0 - 1.0);
        *p = [p[0] * r, p[1] * r, p[2] * r];
    }
    m
}

/// A wavy 100 x 100 grid with two UV charts split at x = 0 (a UV seam).
fn seam_grid() -> Mesh {
    let mut m = Mesh::grid(100, 100, 2.0, 2.0);
    let faces: Vec<_> = m.faces().collect();
    let mut uv = m
        .attr(AttrDomain::Corner, "uv0")
        .cloned()
        .expect("grid has uv0");
    for f in faces {
        let right = m.face_centroid(f)[0] > 0.0;
        for h in m.face_halfedges(f).collect::<Vec<_>>() {
            let p = m.position(m.from_vertex(h));
            let (u, v) = (p[0] * 0.5 + 0.5, p[1] * 0.5 + 0.5);
            uv.as_vec2_mut().expect("vec2")[h.index()] = if right {
                [0.55 + 0.9 * (u - 0.5), v]
            } else {
                [u * 0.9, v]
            };
        }
    }
    m.set_attr(AttrDomain::Corner, "uv0", uv).expect("len");
    for p in m.positions_mut() {
        p[2] = 0.08 * (3.0 * p[0]).sin() * (2.0 * p[1]).cos() + 0.03 * (9.0 * p[1]).sin();
    }
    m
}

fn cases(only: &[String]) -> Vec<Case> {
    // `--only hlab` selects every sample, `--only hlab/hero-man` one of them.
    let want = |n: &str| {
        only.is_empty()
            || only
                .iter()
                .any(|o| n.starts_with(o.as_str()) || o.starts_with(n))
    };
    let ratios = vec![Target::Ratio(0.5), Target::Ratio(0.1)];
    let mut out = Vec::new();
    let single = |name: &str, m: Mesh, t: &[Target]| Case {
        name: name.into(),
        scene: Scene::from_mesh(name, m),
        object: name.into(),
        targets: t.to_vec(),
    };
    if want("plain_sphere") {
        let mut m = Mesh::uv_sphere(1.0, 128, 64);
        m.remove_attr(AttrDomain::Corner, "uv0");
        out.push(single("plain_sphere", m, &ratios));
    }
    if want("sphere") {
        out.push(single("sphere", Mesh::uv_sphere(1.0, 128, 64), &ratios));
    }
    if want("noisy_sphere") {
        out.push(single(
            "noisy_sphere",
            noisy(Mesh::uv_sphere(1.0, 128, 64), 0.01),
            &ratios,
        ));
    }
    if want("seam_grid") {
        out.push(single("seam_grid", seam_grid(), &ratios));
    }
    if want("bench_sphere") {
        let mut m = Mesh::uv_sphere(1.0, 1024, 512);
        m.remove_attr(AttrDomain::Corner, "uv0");
        out.push(single("bench_sphere", m, &ratios));
    }
    if want("body") {
        let dir = root().join("testdata/cc0/makehuman");
        let mut s = Scene::new();
        s.add_object("body", obj(&dir.join("body_full.obj")), None);
        // Base layer: always in the same file as the body.
        s.add_object("shorts", obj(&dir.join("shorts.obj")), None);
        s.add_object("top", obj(&dir.join("top.obj")), None);
        out.push(Case {
            name: "body".into(),
            scene: s,
            object: "body".into(),
            targets: ratios.clone(),
        });
    }
    if want("hlab") {
        let dir = std::env::var_os("HLAB_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| root().join("testdata/hlab"));
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map(|d| d.filter_map(|e| e.ok()).map(|e| e.path()).collect())
            .unwrap_or_default();
        dirs.sort();
        if dirs.is_empty() {
            eprintln!(
                "SKIP hlab: {} not found (scripts/fetch-hlab-samples.sh)",
                dir.display()
            );
        }
        for d in dirs {
            let name = format!("hlab/{}", d.file_name().unwrap().to_string_lossy());
            let selected = only.is_empty()
                || only
                    .iter()
                    .any(|o| o == "hlab" || name.starts_with(o.as_str()));
            if !selected {
                continue;
            }
            let Ok(hero) = std::fs::read(d.join("hero.glb")) else {
                continue;
            };
            let (scene, _) = import_with(&hero, &ImportOptions::default(), None).expect("hero");
            let object = scene.objects[0].name.clone();
            let mut targets = Vec::new();
            for tier in ["mobile", "game", "phone", "crowd"] {
                let Ok(b) = std::fs::read(d.join(format!("{tier}.glb"))) else {
                    continue;
                };
                let (ts, _) = import_with(&b, &ImportOptions::default(), None).expect("tier");
                let m = ts.objects.into_iter().next().expect("tier mesh").mesh;
                let tris = m.triangulate().len();
                targets.push(Target::Tier(tier.into(), tris, Box::new(m)));
            }
            out.push(Case {
                name,
                scene,
                object,
                targets,
            });
        }
    }
    out
}

/// Rewrites bone indices of `m` from skeleton `from` to skeleton `to` by bone
/// name (unknown names keep their index).
fn remap_bones(m: &mut Mesh, from: &Skeleton, to: &Skeleton) {
    let map: Vec<u16> = (0..from.len())
        .map(|i| to.find(&from.bones[i].name).unwrap_or(i as u16))
        .collect();
    let n = m.vertex_slots();
    if let Some(w) = m.skin_weights_mut() {
        for v in 0..n {
            let mut inf: Vec<Influence> = w.get(v).to_vec();
            for x in &mut inf {
                x.bone = map.get(x.bone as usize).copied().unwrap_or(x.bone);
            }
            let _ = w.set(v, &inf);
        }
    }
}

fn tri_count(m: &Mesh) -> usize {
    m.triangulate().len()
}

fn row(case: &str, target: &str, tool: &str, r: &QualityReport, ms: Option<f64>) -> Value {
    json!({
        "case": case, "target": target, "tool": tool,
        "triangles": r.triangles_simplified,
        "hausdorff": r.hausdorff,
        "h_ref_to_simp": r.hausdorff_ref_to_simplified, "h_simp_to_ref": r.hausdorff_simplified_to_ref,
        "mean": r.mean, "rms": r.rms,
        "normal_dev_mean_deg": r.normal_dev_mean_deg, "normal_dev_p95_deg": r.normal_dev_p95_deg,
        "flipped": r.flipped_faces,
        "uv_stretch_ref": r.uv_stretch_reference, "uv_stretch": r.uv_stretch_simplified,
        "uv_degenerate": [r.uv_degenerate.0, r.uv_degenerate.1],
        "boundary_len": [r.boundary_length.0, r.boundary_length.1], "boundary_dev": r.boundary_max_dev,
        "seam_len": [r.seam_length.0, r.seam_length.1], "seam_dev": r.seam_max_dev,
        "weight_err_mean": r.weight_error_mean, "weight_err_max": r.weight_error_max,
        "ms": ms,
    })
}

fn md_row(v: &Value) -> String {
    let f = |k: &str, scale: f64, prec: usize| {
        v[k].as_f64()
            .map(|x| format!("{:.*}", prec, x * scale))
            .unwrap_or("–".into())
    };
    let ratio = |k: &str| {
        let a = &v[k];
        match (a[0].as_f64(), a[1].as_f64()) {
            (Some(x), Some(y)) if x > 0.0 => format!("{:.3}", y / x),
            _ => "–".into(),
        }
    };
    let uv = match (v["uv_stretch_ref"].as_f64(), v["uv_stretch"].as_f64()) {
        (Some(a), Some(b)) => format!(
            "{a:.3}→{b:.3} ({}→{})",
            v["uv_degenerate"][0], v["uv_degenerate"][1]
        ),
        _ => "–".into(),
    };
    let h = format!(
        "{} ({}/{})",
        f("hausdorff", 100.0, 3),
        f("h_ref_to_simp", 100.0, 3),
        f("h_simp_to_ref", 100.0, 3)
    );
    format!(
        "| {} | {} | {} | {} | {} | {} | {} | {} / {} | {} | {} | {} {} | {} {} | {} / {} | {} |",
        v["case"].as_str().unwrap_or(""),
        v["target"].as_str().unwrap_or(""),
        v["tool"].as_str().unwrap_or(""),
        v["triangles"],
        h,
        f("mean", 100.0, 4),
        f("rms", 100.0, 4),
        f("normal_dev_mean_deg", 1.0, 2),
        f("normal_dev_p95_deg", 1.0, 1),
        v["flipped"],
        uv,
        f("boundary_dev", 100.0, 3),
        ratio("boundary_len"),
        f("seam_dev", 100.0, 3),
        ratio("seam_len"),
        f("weight_err_mean", 1.0, 4),
        f("weight_err_max", 1.0, 3),
        f("ms", 1.0, 1),
    )
}

/// Runs `decimate_quality.py` in headless Blender; returns its stdout.
#[allow(clippy::too_many_arguments)]
fn run_blender(
    blender: &str,
    skip: bool,
    threads: usize,
    script: &Path,
    input: &Path,
    out: &Path,
    object: &str,
    ratio: f64,
) -> String {
    if skip {
        return String::new();
    }
    let res = Command::new(blender)
        .args([
            "-b",
            "--factory-startup",
            "-t",
            &threads.to_string(),
            "--python",
        ])
        .arg(script)
        .arg("--")
        .arg("--in")
        .arg(input)
        .arg("--out")
        .arg(out)
        .args(["--object", object, "--ratio", &format!("{ratio:.6}")])
        .output()
        .expect("run blender");
    let mut s = String::from_utf8_lossy(&res.stdout).into_owned();
    if !res.status.success() {
        s.push_str(&String::from_utf8_lossy(&res.stderr));
    }
    s
}

fn main() {
    let mut blender = "/Applications/Blender.app/Contents/MacOS/Blender".to_string();
    let mut work = std::env::temp_dir().join("meshforge-decimate-quality");
    let mut only = Vec::new();
    let mut samples = 100_000usize;
    let mut threads = 4usize;
    let mut json_out = None;
    let mut opts = DecimateOptions::default();
    let mut skip_blender = false;
    let mut cache: Option<PathBuf> = None;
    let mut seams = vec![true];
    let mut guards = vec![true];
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut v = || it.next().expect("flag needs a value");
        match a.as_str() {
            "--blender" => blender = v(),
            "--work" => work = PathBuf::from(v()),
            "--only" => only = v().split(',').map(String::from).collect(),
            "--samples" => samples = v().parse().expect("number"),
            "--threads" => threads = v().parse().expect("number"),
            "--json" => json_out = Some(v()),
            "--uv-weight" => opts.uv_weight = v().parse().expect("number"),
            "--normal-weight" => opts.normal_weight = v().parse().expect("number"),
            "--color-weight" => opts.color_weight = v().parse().expect("number"),
            "--boundary-weight" => opts.boundary_weight = v().parse().expect("number"),
            "--skip-blender" => skip_blender = true,
            // Keep Blender's outputs here and reuse them on later runs (the
            // directory must stay out of git: hlab outputs are hlab data).
            "--blender-cache" => cache = Some(PathBuf::from(v())),
            // `on` (default), `off` (preserve_seams: false) or `both`.
            // `on` (default), `off` (hausdorff_guard: false) or `both`.
            "--guard" => {
                guards = match v().as_str() {
                    "on" => vec![true],
                    "off" => vec![false],
                    "both" => vec![true, false],
                    x => panic!("--guard on|off|both, not {x}"),
                };
            }
            "--seams" => {
                seams = match v().as_str() {
                    "on" => vec![true],
                    "off" => vec![false],
                    "both" => vec![true, false],
                    x => panic!("--seams on|off|both, not {x}"),
                }
            }
            x => panic!("unknown flag {x}"),
        }
    }
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build_global()
        .expect("pool");
    std::fs::create_dir_all(&work).expect("work dir");
    let script = root().join("bench-blender/decimate_quality.py");
    let qo = QualityOptions {
        samples,
        seed: 0x5eed,
    };
    let mut rows = Vec::new();
    println!(
        "| input | target | tool | tris | Hausdorff % | mean % | RMS % | normal ° mean / p95 | flips | UV stretch | boundary dev % len | seam dev % len | weight err mean / max | ms |"
    );
    println!("|---|---|---|---:|---:|---:|---:|---:|---:|---|---|---|---|---:|");
    for case in cases(&only) {
        let reference = case
            .scene
            .objects
            .iter()
            .find(|o| o.name == case.object)
            .expect("object")
            .mesh
            .clone();
        let n_in = tri_count(&reference);
        let tag = case.name.replace('/', "_");
        let input = work.join(format!("{tag}-input.glb"));
        std::fs::write(&input, export_glb(&case.scene).expect("export")).expect("write");
        for t in &case.targets {
            let (label, ratio) = match t {
                Target::Ratio(r) => (format!("{r}"), *r as f64),
                Target::Tier(n, tris, _) => (format!("{n} ({tris})"), *tris as f64 / n_in as f64),
            };
            // Blender.
            let out_dir = cache.clone().unwrap_or_else(|| work.clone());
            std::fs::create_dir_all(&out_dir).expect("cache dir");
            let out = out_dir.join(format!("{tag}-{label}-blender.glb").replace(' ', ""));
            let info_path = out.with_extension("json");
            let cached: Option<Value> = cache
                .as_ref()
                .and_then(|_| std::fs::read(&info_path).ok())
                .and_then(|b| serde_json::from_slice(&b).ok())
                .filter(|_| out.exists());
            let stdout = if cached.is_some() {
                String::new()
            } else {
                run_blender(
                    &blender,
                    skip_blender,
                    threads,
                    &script,
                    &input,
                    &out,
                    &case.object,
                    ratio,
                )
            };
            let info: Option<Value> = cached.or_else(|| {
                stdout
                    .lines()
                    .find_map(|l| l.strip_prefix("RESULT "))
                    .and_then(|j| serde_json::from_str(j).ok())
            });
            if cache.is_some() {
                if let Some(i) = &info {
                    std::fs::write(&info_path, i.to_string()).expect("write cache info");
                }
            }
            let mut target_tris = (ratio * n_in as f64).round() as usize;
            if let Some(info) = &info {
                let bytes = std::fs::read(&out).expect("blender output");
                let (bs, _) = import_with(&bytes, &ImportOptions::default(), None).expect("import");
                let bo = bs
                    .objects
                    .iter()
                    .find(|o| o.name == case.object)
                    .unwrap_or(&bs.objects[0]);
                let mut bm = bo.mesh.clone();
                // Blender re-exports the joints in its own order: match bones by name.
                let ro = case.scene.objects.iter().find(|o| o.name == case.object);
                if let (Some(rs), Some(bsk)) = (
                    ro.and_then(|o| o.skeleton)
                        .map(|i| &case.scene.skeletons[i]),
                    bo.skeleton.map(|i| &bs.skeletons[i]),
                ) {
                    remap_bones(&mut bm, bsk, rs);
                }
                target_tris = tri_count(&bm);
                let r = compare(&reference, &bm, &qo);
                let v = row(&case.name, &label, "Blender", &r, info["apply_ms"].as_f64());
                println!("{}", md_row(&v));
                rows.push(v);
                if cache.is_none() {
                    let _ = std::fs::remove_file(&out);
                }
            } else if !skip_blender {
                eprintln!("blender failed for {} {label}:\n{stdout}", case.name);
            }
            // meshforge, to Blender's count.
            for (&guard, &keep_seams) in guards
                .iter()
                .flat_map(|g| seams.iter().map(move |s| (g, s)))
            {
                let mut m = reference.clone();
                let o = DecimateOptions {
                    preserve_seams: keep_seams,
                    hausdorff_guard: guard,
                    ..opts.clone()
                };
                let t0 = Instant::now();
                let dr =
                    decimate(&mut m, DecimateTarget::Triangles(target_tris), &o).expect("decimate");
                let ms = t0.elapsed().as_secs_f64() * 1000.0;
                m.validate().expect("valid");
                let r = compare(&reference, &m, &qo);
                let tool = match (guard, keep_seams) {
                    (true, true) => "meshforge",
                    (true, false) => "meshforge seams off",
                    (false, true) => "meshforge fast",
                    (false, false) => "meshforge fast seams off",
                };
                let mut v = row(&case.name, &label, tool, &r, Some(ms));
                v["reached_target"] = json!(dr.reached_target);
                println!("{}", md_row(&v));
                rows.push(v);
            }
            // hlab's own tier.
            if let Target::Tier(_, _, tier) = t {
                let r = compare(&reference, tier, &qo);
                let v = row(&case.name, &label, "hlab tier", &r, None);
                println!("{}", md_row(&v));
                rows.push(v);
            }
        }
        let _ = std::fs::remove_file(&input);
    }
    if let Some(p) = json_out {
        std::fs::write(
            &p,
            serde_json::to_string_pretty(&json!({ "rows": rows })).expect("json"),
        )
        .expect("write json");
    }
}
