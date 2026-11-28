//! meshforge-lab: parameter hot-reload harness for the skin weights.
//!
//! Loads the bodies once, then on every change of a params JSON file
//! re-runs `auto_weights` (and the transfer to the garment file), computes
//! the council metrics, diffs them against the previous run and hlab's
//! weights, and renders the requested close-ups. See docs/lab.md.
//!
//! ```text
//! meshforge-lab --watch params.json [--minutes N] [--max-runs N]
//! meshforge-lab --once params.json
//! meshforge-lab --sweep sweep.json
//!   [--out DIR] [--baseline DIR] [--cc0 DIR] [--threads N] [--poll-ms N]
//! ```

mod bodies;
#[allow(dead_code, clippy::all)]
#[path = "../../meshforge/tests/support/correctives.rs"]
mod correctives;
#[allow(dead_code, clippy::all)]
#[path = "../../meshforge/tests/support/gltf_anim.rs"]
mod gltf_anim;
#[allow(clippy::needless_range_loop)] // shared with the test harness, kept as written there
#[path = "../../meshforge/tests/support/rebuild.rs"]
mod rebuild;
#[allow(dead_code, clippy::all)]
#[path = "../../meshforge/tests/common/humanoid.rs"]
mod humanoid;
mod metrics;
mod params;
mod render;
#[allow(dead_code, clippy::all)]
#[path = "../../meshforge/tests/support/xfer.rs"]
mod xfer;

use bodies::{Body, Roots};
use meshforge::weights::{
    auto_weights_with, transfer_weights_prepared, Influences4, SkinnedMeshRef, TransferSource,
    TriMeshRef,
};
use params::Params;
use rayon::prelude::*;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

fn install_signals() {
    // SAFETY: the handler only stores to an atomic (async-signal-safe).
    unsafe {
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
    }
}

fn stopping() -> bool {
    STOP.load(Ordering::SeqCst)
}

/// Peak resident set (bytes) so far.
fn peak_rss() -> u64 {
    // SAFETY: getrusage writes into the zeroed struct we pass.
    unsafe {
        let mut u: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut u);
        let v = u.ru_maxrss as u64;
        if cfg!(target_os = "macos") {
            v
        } else {
            v * 1024
        }
    }
}

type Metrics = BTreeMap<String, f64>;

struct Session {
    roots: Roots,
    out: PathBuf,
    bodies: HashMap<String, Body>,
    /// Column A metrics per (body, corrective mode, poses, selection).
    a_cache: HashMap<String, Metrics>,
    /// The previous run's columns: body → column → metrics.
    prev: Option<BTreeMap<String, BTreeMap<String, Metrics>>>,
    run: usize,
}

struct RunOut {
    dir: PathBuf,
    cols: BTreeMap<String, BTreeMap<String, Metrics>>,
    abandoned: bool,
}

fn next_run(out: &Path) -> usize {
    std::fs::read_dir(out)
        .ok()
        .map(|rd| {
            rd.filter_map(|e| e.ok()?.file_name().to_str()?.parse::<usize>().ok())
                .max()
                .map_or(1, |m| m + 1)
        })
        .unwrap_or(1)
}

impl Session {
    /// Loads the bodies `want` names and drops the others (memory cap).
    fn ensure(&mut self, want: &[String]) -> Vec<String> {
        self.bodies.retain(|k, _| want.contains(k));
        let missing: Vec<String> = want
            .iter()
            .filter(|k| !self.bodies.contains_key(*k))
            .cloned()
            .collect();
        let mut errs = Vec::new();
        if !missing.is_empty() {
            let t = Instant::now();
            let loaded: Vec<(String, Result<Body, String>)> = missing
                .par_iter()
                .map(|k| (k.clone(), bodies::load(k, &self.roots)))
                .collect();
            for (k, b) in loaded {
                match b {
                    Ok(b) => {
                        eprintln!(
                            "loaded {k}: {} verts, {} tris, base layer {} tris, {}{}, ~{:.0} MB",
                            b.pos.len(),
                            b.tris.len(),
                            b.base_tris.len(),
                            if b.synthetic {
                                "synthetic poses"
                            } else {
                                "hlab clips"
                            },
                            if b.has_correctives() {
                                ", correctives"
                            } else {
                                ""
                            },
                            b.approx_bytes() as f64 / 1e6
                        );
                        self.bodies.insert(k, b);
                    }
                    Err(e) => errs.push(format!("{k}: {e}")),
                }
            }
            eprintln!("load: {:.2} s", t.elapsed().as_secs_f64());
        }
        errs
    }

    fn run(
        &mut self,
        p: &Params,
        raw: &Value,
        changed_at: Option<SystemTime>,
        label: &str,
    ) -> Option<RunOut> {
        let t0 = Instant::now();
        let errs = self.ensure(&p.bodies);
        for e in &errs {
            eprintln!("ERROR {e}");
        }
        let n = self.run.max(next_run(&self.out));
        self.run = n + 1;
        let dir = self.out.join(n.to_string());
        if let Err(e) = std::fs::create_dir_all(&dir) {
            eprintln!("ERROR {}: {e}", dir.display());
            return None;
        }
        let keys: Vec<&String> = p
            .bodies
            .iter()
            .filter(|k| self.bodies.contains_key(*k))
            .collect();
        let modes = &p.correctives;
        let sel_key = format!("{:?}|{:?}", p.poses, p.metrics);
        // Weights + metrics per body, in parallel.
        let per: Vec<_> = keys
            .par_iter()
            .map(|k| {
                if stopping() {
                    return None;
                }
                let b = &self.bodies[*k];
                let tw = Instant::now();
                let out = match auto_weights_with(
                    &TriMeshRef::new(&b.pos, &b.idx),
                    &b.skel,
                    &p.options,
                ) {
                    Ok(o) => o,
                    Err(e) => return Some((k.to_string(), Err(format!("auto_weights: {e}")))),
                };
                let wms = tw.elapsed().as_secs_f64() * 1e3;
                let wb = out.weights;
                let gwb = b.garment.as_ref().and_then(|g| {
                    let ww: Vec<Influences4> = b.rep.iter().map(|&i| wb[i]).collect();
                    let src = SkinnedMeshRef {
                        mesh: TriMeshRef::new(&b.wpos, &b.sidx),
                        weights: &ww,
                    };
                    let s = TransferSource::new(&src).ok()?;
                    transfer_weights_prepared(
                        &s,
                        &TriMeshRef::new(&g.pos, &g.idx),
                        &p.options.transfer,
                    )
                    .ok()
                    .map(|x| x.0.weights)
                });
                let tm = Instant::now();
                let mut cols = BTreeMap::new();
                let mut a_new = Vec::new();
                for m in modes {
                    // `rebuilt`: B with hlab's shoulder/elbow correctives
                    // rebuilt from B's weights (B+cR), A with hlab's shipped
                    // ones (A+c).
                    let rebuilt = m == "rebuilt";
                    let shipped = m == "shipped" || rebuilt;
                    if shipped && !b.has_correctives() {
                        continue;
                    }
                    let over = if rebuilt { b.rebuilt_src(&wb) } else { None };
                    if rebuilt && over.is_none() {
                        continue;
                    }
                    let suf = if rebuilt { "+cR" } else if shipped { "+c" } else { "" };
                    cols.insert(
                        format!("B{suf}"),
                        metrics::eval(
                            b,
                            &wb,
                            shipped,
                            &p.poses,
                            &p.metrics,
                            gwb.as_deref(),
                            over.as_ref(),
                        ),
                    );
                    let suf = if shipped { "+c" } else { "" };
                    if let Some(wa) = &b.wa {
                        if rebuilt && modes.iter().any(|x| x == "shipped") {
                            continue;
                        }
                        let am = if shipped { "shipped" } else { "none" };
                        let ak = format!("{k}|{am}|{sel_key}");
                        let a = match self.a_cache.get(&ak) {
                            Some(a) => a.clone(),
                            None => {
                                let g = b.garment.as_ref().map(|g| g.wa.as_slice());
                                let a = metrics::eval(
                                    b, wa, shipped, &p.poses, &p.metrics, g, None,
                                );
                                a_new.push((ak, a.clone()));
                                a
                            }
                        };
                        cols.insert(format!("A{suf}"), a);
                    }
                }
                let mms = tm.elapsed().as_secs_f64() * 1e3;
                Some((
                    k.to_string(),
                    Ok((cols, wb, wms, mms, out.report.warnings, a_new)),
                ))
            })
            .collect();
        let abandoned = per.iter().any(|x| x.is_none());
        let mut cols_all = BTreeMap::new();
        let mut timing = BTreeMap::new();
        let mut weights: HashMap<String, Vec<Influences4>> = HashMap::new();
        let mut body_json = serde_json::Map::new();
        for (k, r) in per.into_iter().flatten() {
            match r {
                Ok((cols, wb, wms, mms, warns, a_new)) => {
                    for (ak, a) in a_new {
                        self.a_cache.insert(ak, a);
                    }
                    timing.insert(k.clone(), (wms, mms));
                    body_json.insert(
                        k.clone(),
                        json!({"weights_ms": wms, "metrics_ms": mms, "warnings": warns,
                               "synthetic_poses": self.bodies[&k].synthetic, "columns": cols}),
                    );
                    cols_all.insert(k.clone(), cols);
                    weights.insert(k, wb);
                }
                Err(e) => {
                    eprintln!("ERROR {k}: {e}");
                    body_json.insert(k, json!({"error": e}));
                }
            }
        }
        let metrics_s = t0.elapsed().as_secs_f64();
        let lat = changed_at.and_then(|c| SystemTime::now().duration_since(c).ok());
        let mut doc = json!({
            "run": n, "label": label, "params": raw,
            "options_effective": format!("{:?}", p.options),
            "bodies": body_json, "abandoned": abandoned,
            "seconds_metrics": metrics_s,
            "edit_to_metrics_s": lat.map(|d| d.as_secs_f64()),
            "peak_rss_mb": peak_rss() as f64 / 1e6,
        });
        let diff = diff_doc(&cols_all, self.prev.as_ref());
        doc["diff_prev"] = diff;
        let write = |doc: &Value| {
            let tmp = dir.join("metrics.json.tmp");
            let _ = std::fs::write(&tmp, serde_json::to_vec_pretty(doc).unwrap());
            let _ = std::fs::rename(&tmp, dir.join("metrics.json"));
        };
        write(&doc);
        print_table(
            n,
            label,
            &cols_all,
            self.prev.as_ref(),
            &timing,
            metrics_s,
            lat,
        );
        // Renders.
        let tr = Instant::now();
        let mut rendered = Vec::new();
        for (i, r) in p.renders.iter().enumerate() {
            if stopping() {
                break;
            }
            match self.render(r, &weights, &dir, i) {
                Ok(f) => {
                    eprintln!("render {}", f.display());
                    rendered.push(f.display().to_string());
                }
                Err(e) => eprintln!("render {} {}: {e}", r.body, r.pose),
            }
        }
        if !p.renders.is_empty() {
            let lat_r = changed_at.and_then(|c| SystemTime::now().duration_since(c).ok());
            doc["renders"] = json!(rendered);
            doc["seconds_renders"] = json!(tr.elapsed().as_secs_f64());
            doc["edit_to_renders_s"] = json!(lat_r.map(|d| d.as_secs_f64()));
            write(&doc);
            eprintln!(
                "renders: {} in {:.2} s{}",
                rendered.len(),
                tr.elapsed().as_secs_f64(),
                lat_r.map_or(String::new(), |d| format!(
                    " (edit -> renders {:.2} s)",
                    d.as_secs_f64()
                ))
            );
        }
        eprintln!(
            "peak RSS {:.0} MB, wrote {}",
            peak_rss() as f64 / 1e6,
            dir.join("metrics.json").display()
        );
        if !abandoned {
            self.prev = Some(cols_all.clone());
        }
        Some(RunOut {
            dir,
            cols: cols_all,
            abandoned,
        })
    }

    fn render(
        &mut self,
        r: &params::Render,
        weights: &HashMap<String, Vec<Influences4>>,
        dir: &Path,
        i: usize,
    ) -> Result<PathBuf, String> {
        let b = self
            .bodies
            .get(&r.body)
            .ok_or("body not in this run's bodies (add it to \"bodies\")")?;
        let frames = &b.frames[&r.pose];
        let k = r.frame.min(frames.len().saturating_sub(1));
        let pose = frames.get(k).ok_or("pose has no frames on this body")?;
        let rebuilt = r.correctives == "rebuilt";
        let shipped = r.correctives == "shipped" || rebuilt;
        if shipped && !b.has_correctives() {
            return Err("no correctives on this body".into());
        }
        let src = b.src(&r.pose, k, shipped);
        // `rebuilt`: column B with correctives rebuilt from B's weights.
        let src_b: Option<Vec<meshforge::Point3>> = if rebuilt {
            let wb = weights.get(&r.body).ok_or("no weights this run")?;
            let m = b.rebuilt_src(wb).ok_or("cannot rebuild correctives on this body")?;
            Some(m[&r.pose][k].clone())
        } else {
            None
        };
        let find = |n: &str| humanoid::find(&b.skel, n);
        let (region, center, views, half) =
            render::region(&r.pose, pose, &find).ok_or("region joints missing")?;
        let mut cols = Vec::new();
        for c in &r.columns {
            let w = match c.as_str() {
                "A" => match &b.wa {
                    Some(w) => w,
                    None => continue,
                },
                _ => weights.get(&r.body).ok_or("no weights this run")?,
            };
            let s = match (c.as_str(), &src_b) {
                ("B", Some(sb)) => sb.as_slice(),
                _ => src,
            };
            let q = meshforge::weights::metrics::skin_lbs(s, w, &b.skel, pose);
            cols.push((c.chars().next().unwrap(), q));
        }
        if cols.is_empty() {
            return Err("no column to draw".into());
        }
        let img = render::sheet(&cols, &b.tris, &b.part, center, &views, half, r.size)?;
        let name = format!(
            "render{i:02}_{}_{}_f{k}{}_{}.png",
            r.body.replace('/', "-"),
            r.pose,
            if rebuilt { "_cR" } else if shipped { "_c" } else { "" },
            region.replace(' ', "-")
        );
        let f = dir.join(name);
        let tmp = f.with_extension("png.tmp");
        std::fs::write(&tmp, render::png(&img)).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &f).map_err(|e| e.to_string())?;
        Ok(f)
    }
}

fn better(name: &str, new: f64, old: f64) -> std::cmp::Ordering {
    let (a, b) = if metrics::abs_counts(name) {
        (new.abs(), old.abs())
    } else {
        (new, old)
    };
    if metrics::higher_is_better(name) {
        a.total_cmp(&b)
    } else {
        b.total_cmp(&a)
    }
}

fn verdict(o: std::cmp::Ordering) -> &'static str {
    match o {
        std::cmp::Ordering::Greater => "better",
        std::cmp::Ordering::Less => "worse",
        std::cmp::Ordering::Equal => "same",
    }
}

fn diff_doc(
    cur: &BTreeMap<String, BTreeMap<String, Metrics>>,
    prev: Option<&BTreeMap<String, BTreeMap<String, Metrics>>>,
) -> Value {
    let mut out = serde_json::Map::new();
    for (k, cols) in cur {
        for (c, m) in cols {
            if !c.starts_with('B') {
                continue;
            }
            let a = cols.get(&c.replacen('B', "A", 1));
            let p = prev.and_then(|p| p.get(k)?.get(c));
            let mut row = serde_json::Map::new();
            for (name, &v) in m {
                let mut e = serde_json::Map::new();
                e.insert("value".into(), json!(v));
                if let Some(pv) = p.and_then(|p| p.get(name)) {
                    e.insert("delta_prev".into(), json!(v - pv));
                    e.insert("vs_prev".into(), json!(verdict(better(name, v, *pv))));
                }
                if let Some(av) = a.and_then(|a| a.get(name)) {
                    e.insert("hlab".into(), json!(av));
                    e.insert("vs_hlab".into(), json!(verdict(better(name, v, *av))));
                }
                row.insert(name.clone(), Value::Object(e));
            }
            out.insert(format!("{k} {c}"), Value::Object(row));
        }
    }
    Value::Object(out)
}

fn fmt(v: f64) -> String {
    if v.is_nan() {
        "-".into()
    } else if v.is_infinite() {
        "inf".into()
    } else if (v.fract() == 0.0 && v.abs() < 1e6) || v.abs() >= 100.0 {
        format!("{v:.0}")
    } else if v.abs() >= 10.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.3}")
    }
}

/// Compact table: per corrective mode, one row per metric, one cell per
/// body: `B (Δprev)` with `*` better / `!` worse than the previous run, and
/// hlab's value after `|`.
fn print_table(
    n: usize,
    label: &str,
    cur: &BTreeMap<String, BTreeMap<String, Metrics>>,
    prev: Option<&BTreeMap<String, BTreeMap<String, Metrics>>>,
    timing: &BTreeMap<String, (f64, f64)>,
    secs: f64,
    lat: Option<Duration>,
) {
    println!(
        "\n== run {n}{} : metrics in {secs:.2} s{}",
        if label.is_empty() {
            String::new()
        } else {
            format!(" [{label}]")
        },
        lat.map_or(String::new(), |d| format!(
            " (edit -> metrics {:.2} s)",
            d.as_secs_f64()
        ))
    );
    println!(
        "   weights ms: {}",
        timing
            .iter()
            .map(|(k, (w, m))| format!("{k} {w:.0} (metrics {m:.0})"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    for col in ["B", "B+c"] {
        let bodies: Vec<&String> = cur.keys().filter(|k| cur[*k].contains_key(col)).collect();
        if bodies.is_empty() {
            continue;
        }
        let mut names: Vec<&String> = bodies.iter().flat_map(|k| cur[*k][col].keys()).collect();
        names.sort();
        names.dedup();
        const W: usize = 28;
        print!(
            "{:<22}",
            format!("[{col}] | hlab {}", if col == "B" { "A" } else { "A+c" })
        );
        for k in &bodies {
            print!("| {:<W$}", k);
        }
        println!();
        for name in names {
            print!("{name:<22}");
            for k in &bodies {
                let cell = match cur[*k][col].get(name) {
                    None => String::new(),
                    Some(&v) => {
                        let mut s = fmt(v);
                        if let Some(&pv) = prev.and_then(|p| p.get(*k)?.get(col)?.get(name)) {
                            if (v - pv).abs() > 1e-9 {
                                s += &format!(
                                    " ({}{}){}",
                                    if v > pv { "+" } else { "" },
                                    fmt(v - pv),
                                    match better(name, v, pv) {
                                        std::cmp::Ordering::Greater => "*",
                                        std::cmp::Ordering::Less => "!",
                                        _ => "",
                                    }
                                );
                            }
                        }
                        let ac = col.replacen('B', "A", 1);
                        if let Some(&av) = cur[*k].get(&ac).and_then(|a| a.get(name)) {
                            s += &format!(" | {}", fmt(av));
                        }
                        s
                    }
                };
                print!("| {cell:<W$}");
            }
            println!();
        }
    }
}

struct Args {
    mode: String,
    file: PathBuf,
    out: PathBuf,
    roots: Roots,
    minutes: Option<f64>,
    max_runs: Option<usize>,
    threads: usize,
    poll_ms: u64,
}

fn usage() -> ! {
    eprintln!(
        "usage: meshforge-lab (--watch FILE [--minutes N] [--max-runs N] | --once FILE | --sweep FILE)\n\
         \x20      [--out DIR] [--baseline DIR] [--cc0 DIR] [--threads N] [--poll-ms N]\n\
         see docs/lab.md"
    );
    std::process::exit(64)
}

fn parse_args() -> Args {
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let baseline = std::env::var_os("MESHFORGE_BASELINE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join("NonCloud/PAZA/Projects/humanoid-lab/out/modelii-baseline")
        });
    let mut a = Args {
        mode: String::new(),
        file: PathBuf::new(),
        out: repo.join("bench-results/local/lab"),
        roots: Roots {
            baseline,
            cc0: repo.join("testdata/cc0/makehuman"),
        },
        minutes: None,
        max_runs: None,
        threads: 2,
        poll_ms: 50,
    };
    let mut it = std::env::args().skip(1);
    while let Some(x) = it.next() {
        let mut val = || it.next().unwrap_or_else(|| usage());
        match x.as_str() {
            "--watch" | "--once" | "--sweep" => {
                a.mode = x[2..].to_string();
                a.file = PathBuf::from(val());
            }
            "--out" => a.out = PathBuf::from(val()),
            "--baseline" => a.roots.baseline = PathBuf::from(val()),
            "--cc0" => a.roots.cc0 = PathBuf::from(val()),
            "--minutes" => a.minutes = Some(val().parse().unwrap_or_else(|_| usage())),
            "--max-runs" => a.max_runs = Some(val().parse().unwrap_or_else(|_| usage())),
            "--threads" => a.threads = val().parse().unwrap_or_else(|_| usage()),
            "--poll-ms" => a.poll_ms = val().parse().unwrap_or_else(|_| usage()),
            _ => usage(),
        }
    }
    if a.mode.is_empty() {
        usage();
    }
    a
}

/// Reads and parses the params file. Err keeps the caller's last good state.
fn read_params(f: &Path) -> Result<(Value, Params), String> {
    let bytes = std::fs::read(f).map_err(|e| format!("{}: {e}", f.display()))?;
    let v: Value = serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", f.display()))?;
    let p = params::parse(&v)?;
    Ok((v, p))
}

fn stamp(f: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(f).ok()?;
    Some((m.modified().ok()?, m.len()))
}

fn watch(s: &mut Session, a: &Args) {
    let deadline = a
        .minutes
        .map(|m| Instant::now() + Duration::from_secs_f64(60.0 * m));
    let poll = Duration::from_millis(a.poll_ms.max(10));
    let mut runs = 0usize;
    let mut last_bytes: Option<Vec<u8>> = None;
    let mut last_stamp = None;
    let mut first = true;
    eprintln!(
        "watching {} (poll {} ms{}); Ctrl-C or SIGTERM stops",
        a.file.display(),
        poll.as_millis(),
        deadline.map_or(String::new(), |_| format!(
            ", for {} min",
            a.minutes.unwrap()
        ))
    );
    loop {
        if stopping()
            || deadline.is_some_and(|d| Instant::now() >= d)
            || a.max_runs.is_some_and(|m| runs >= m)
        {
            break;
        }
        let st = stamp(&a.file);
        if !first && (st.is_none() || st == last_stamp) {
            std::thread::sleep(poll);
            continue;
        }
        // Debounce: wait until the file holds still for two polls (editors
        // write temp files, truncate, then write).
        let mut held = st;
        loop {
            std::thread::sleep(poll);
            let now = stamp(&a.file);
            if now == held || stopping() {
                break;
            }
            held = now;
        }
        last_stamp = held;
        first = false;
        let Ok(bytes) = std::fs::read(&a.file) else {
            continue;
        };
        if last_bytes.as_deref() == Some(&bytes[..]) {
            continue;
        }
        let changed = held.map(|h| h.0);
        match read_params(&a.file) {
            Ok((v, p)) => {
                last_bytes = Some(bytes);
                s.run(&p, &v, changed, "");
                runs += 1;
            }
            Err(e) => {
                // Keep the last good state; the next save retries.
                eprintln!("ERROR (keeping the last good params): {e}");
                last_bytes = Some(bytes);
            }
        }
    }
    eprintln!(
        "stopped after {runs} run(s){}",
        if stopping() { " (signal)" } else { "" }
    );
}

fn sweep(s: &mut Session, a: &Args) {
    let v: Value = match std::fs::read(&a.file)
        .map_err(|e| e.to_string())
        .and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()))
    {
        Ok(v) => v,
        Err(e) => {
            eprintln!("ERROR {}: {e}", a.file.display());
            std::process::exit(65);
        }
    };
    let grid = match params::sweep_grid(&v) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("ERROR {e}");
            std::process::exit(65);
        }
    };
    let t0 = Instant::now();
    eprintln!("sweep: {} points", grid.len());
    let mut rows: Vec<(String, String, BTreeMap<String, f64>)> = Vec::new();
    let mut summary_names: Vec<String> = Vec::new();
    for (i, (label, pv)) in grid.iter().enumerate() {
        if stopping() {
            eprintln!("sweep stopped by signal after {i} points");
            break;
        }
        let p = match params::parse(pv) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("ERROR point {label}: {e}");
                continue;
            }
        };
        let Some(r) = s.run(&p, pv, None, label) else {
            continue;
        };
        // Worst over bodies, per metric, per column kind.
        let mut worst: BTreeMap<String, f64> = BTreeMap::new();
        for cols in r.cols.values() {
            for (c, m) in cols {
                if !c.starts_with('B') {
                    continue;
                }
                for (name, &x) in m {
                    if !p.summary.is_empty() && !p.summary.iter().any(|s| params::selects(s, name))
                    {
                        continue;
                    }
                    let key = format!("{c} {name}");
                    let e = worst.entry(key).or_insert(x);
                    if better(name, x, *e) == std::cmp::Ordering::Less {
                        *e = x;
                    }
                }
            }
        }
        for k in worst.keys() {
            if !summary_names.contains(k) {
                summary_names.push(k.clone());
            }
        }
        rows.push((label.clone(), r.dir.display().to_string(), worst));
        if r.abandoned {
            break;
        }
    }
    println!(
        "\n== sweep: {} points in {:.1} s (worst over bodies)",
        rows.len(),
        t0.elapsed().as_secs_f64()
    );
    print!("{:<40}", "point");
    for n in &summary_names {
        print!(" {n:>18}");
    }
    println!();
    for (l, _, w) in &rows {
        print!("{l:<40}");
        for n in &summary_names {
            print!(" {:>18}", w.get(n).map_or("-".into(), |&x| fmt(x)));
        }
        println!();
    }
    let doc = json!({
        "sweep": v.get("sweep"),
        "seconds": t0.elapsed().as_secs_f64(),
        "points": rows.iter().map(|(l, d, w)| json!({"label": l, "dir": d, "worst": w})).collect::<Vec<_>>(),
    });
    let f = s
        .out
        .join(format!("sweep-{}.json", s.run.saturating_sub(1)));
    let _ = std::fs::write(&f, serde_json::to_vec_pretty(&doc).unwrap());
    eprintln!("wrote {}", f.display());
}

fn main() {
    install_signals();
    let a = parse_args();
    let _ = rayon::ThreadPoolBuilder::new()
        .num_threads(a.threads.max(1))
        .build_global();
    if let Err(e) = std::fs::create_dir_all(&a.out) {
        eprintln!("ERROR {}: {e}", a.out.display());
        std::process::exit(73);
    }
    let mut s = Session {
        roots: Roots {
            baseline: a.roots.baseline.clone(),
            cc0: a.roots.cc0.clone(),
        },
        run: next_run(&a.out),
        out: a.out.clone(),
        bodies: HashMap::new(),
        a_cache: HashMap::new(),
        prev: None,
    };
    match a.mode.as_str() {
        "watch" => watch(&mut s, &a),
        "sweep" => sweep(&mut s, &a),
        _ => match read_params(&a.file) {
            Ok((v, p)) => {
                s.run(&p, &v, None, "");
            }
            Err(e) => {
                eprintln!("ERROR {e}");
                std::process::exit(65);
            }
        },
    }
    eprintln!("peak RSS {:.0} MB", peak_rss() as f64 / 1e6);
}
