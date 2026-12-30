//! bench-quality: the quality half of every timed bench-blender case.
//!
//! ```sh
//! target/release/bench-quality --cases bench-blender/cases.json \
//!   --dir bench-results/<node>/<date> [--samples 100000] [--case NAME]... [--out FILE]
//! ```
//!
//! In the same job as the timings, `blender_bench.py --mesh-out` and
//! `meshforge-bench --mesh-out` write each case's result mesh (untimed) to
//! `<dir>/meshes/blender/` and `<dir>/meshes/meshforge/` (format:
//! `meshforge_bench::meshfile`). This tool compares the two per case and
//! writes `<dir>/quality.json`, which `compare.py` prints next to every
//! speed row (and without which it prints no speed number).
//!
//! What is measured, by op (see bench-blender/README.md, "Quality check"):
//!
//! * every geometric op: two-sided sampled Hausdorff and mean distance
//!   between the two results in % of Blender's bounding-box diagonal
//!   (`ops::decimate::quality::compare`, Blender's result as reference),
//!   face-normal deviation at the samples (mean, p95, max), closed /
//!   boundary / non-manifold edges of both from the raw polygons, signed
//!   volume of both when closed;
//! * `decimate`: also each result against the input;
//! * `uv_*`: stretch, flips, overlap and packing of both (`uv::measure`);
//!   `uv_relax` also against the input's own UVs (packing is not judged:
//!   relaxing does not pack), `uv_pin_reunwrap` also how far each tool moved
//!   the pinned UVs (`<case>.pins.json`);
//! * `vertex_normals`: per-vertex angle of ours and Blender's against an f64
//!   reference and against each other;
//! * `gltf_export`: both .glb files read back (positions, normals, indices)
//!   against the input, the triangles of the two files against each other,
//!   both imported by `meshforge::io::gltf::import`, and their sizes.
//!
//! The verdict thresholds are each case's `quality` block in `cases.json`.

use meshforge::ops::decimate::quality::{compare, QualityOptions, QualityReport};
use meshforge::{Mesh, Point3};
use meshforge_bench::meshfile::{signed_volume, MeshFile, Topology};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

#[path = "../cloth_quality.rs"]
mod cloth_quality;
#[path = "../remesh_quality.rs"]
mod remesh_quality;

const SCHEMA: &str = "meshforge-bench-quality/1";

struct Args {
    cases: String,
    dir: PathBuf,
    out: Option<PathBuf>,
    samples: usize,
    case: Vec<String>,
}

fn parse_args() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    let mut a = Args {
        cases: String::new(),
        dir: PathBuf::new(),
        out: None,
        samples: 100_000,
        case: Vec::new(),
    };
    let need = |it: &mut std::iter::Skip<std::env::Args>, f: &str| {
        it.next().ok_or(format!("{f} needs a value"))
    };
    while let Some(x) = it.next() {
        match x.as_str() {
            "--cases" => a.cases = need(&mut it, "--cases")?,
            "--dir" => a.dir = need(&mut it, "--dir")?.into(),
            "--out" => a.out = Some(need(&mut it, "--out")?.into()),
            "--samples" => {
                a.samples = need(&mut it, "--samples")?
                    .parse()
                    .map_err(|e| format!("--samples: {e}"))?
            }
            "--case" => a.case.push(need(&mut it, "--case")?),
            o => {
                return Err(format!(
                    "unknown option {o}\nusage: bench-quality --cases cases.json --dir RESULTS_DIR [--samples N] [--case NAME]... [--out FILE]"
                ))
            }
        }
    }
    if a.cases.is_empty() || a.dir.as_os_str().is_empty() {
        return Err("--cases and --dir are required".into());
    }
    Ok(a)
}

/// Verdict thresholds of a case (`cases.json` `quality`), with defaults.
struct Tol {
    match_h: f64,
    match_n: f64,
    tol_h: f64,
    tol_n: f64,
    volume_rel: f64,
    vs_blender_ratio: f64,
    vn_max: f64,
}

impl Tol {
    fn of(case: &Value) -> Tol {
        let q = case.get("quality").cloned().unwrap_or(json!({}));
        let g = |k: &str, d: f64| q.get(k).and_then(Value::as_f64).unwrap_or(d);
        let match_h = g("match_hausdorff_pct", 1e-4);
        let match_n = g("match_normal_mean_deg", 0.05);
        Tol {
            match_h,
            match_n,
            tol_h: g("tol_hausdorff_pct", match_h),
            tol_n: g("tol_normal_mean_deg", match_n),
            volume_rel: g("volume_rel_tol", 1e-3),
            vs_blender_ratio: g("tol_vs_blender_ratio", 1.25),
            vn_max: g("match_vertex_normal_max_deg", 0.01),
        }
    }
}

fn r(x: f64) -> f64 {
    // Keep the JSON readable: 6 significant digits.
    if x == 0.0 || !x.is_finite() {
        return x;
    }
    let d = 5 - x.abs().log10().floor() as i32;
    let p = 10f64.powi(d.clamp(-300, 300));
    (x * p).round() / p
}

fn qrep(q: &QualityReport) -> Value {
    json!({
        "hausdorff_pct": r(q.hausdorff as f64 * 100.0),
        "mean_pct": r(q.mean as f64 * 100.0),
        "rms_pct": r(q.rms as f64 * 100.0),
        "normal_mean_deg": r(q.normal_dev_mean_deg as f64),
        "normal_p95_deg": r(q.normal_dev_p95_deg as f64),
        "normal_max_deg": r(q.normal_dev_max_deg as f64),
        "flipped_faces": q.flipped_faces,
        "triangles": [q.triangles_reference, q.triangles_simplified],
    })
}

fn topo(t: &Topology) -> Value {
    json!({
        "edges": t.edges, "closed": t.closed(), "boundary_edges": t.boundary_edges,
        "nonmanifold_edges": t.nonmanifold_edges, "misoriented_edges": t.misoriented_edges,
    })
}

fn load(path: &Path) -> Result<MeshFile, String> {
    MeshFile::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn mesh(f: &MeshFile) -> Result<Mesh, String> {
    f.to_mesh(&f.pos)
}

fn fmt_pct(x: f64) -> String {
    if x == 0.0 {
        "0".into()
    } else if x < 1e-3 {
        format!("{x:.1e}")
    } else {
        format!("{x:.3}")
    }
}

// ---------------------------------------------------------------------------
// Geometric ops: both results against each other.
// ---------------------------------------------------------------------------

struct Geo {
    q: QualityReport,
    tb: Topology,
    tm: Topology,
    vol: Option<(f64, f64, f64)>,
    json: Value,
}

fn geometry(b: &MeshFile, m: &MeshFile, samples: usize) -> Result<Geo, String> {
    let (mb, mm) = (mesh(b)?, mesh(m)?);
    let q = compare(
        &mb,
        &mm,
        &QualityOptions {
            samples,
            ..Default::default()
        },
    );
    let (tb, tm) = (Topology::of(b), Topology::of(m));
    let vol = (tb.closed() && tm.closed()).then(|| {
        let (vb, vm) = (signed_volume(&b.pos, b), signed_volume(&m.pos, m));
        (vb, vm, (vm - vb).abs() / vb.abs().max(1e-300))
    });
    // Same counts and corner lists: also the largest per-vertex difference.
    let same_topology = b.sizes == m.sizes && b.corners == m.corners;
    let max_vertex_delta = (b.pos.len() == m.pos.len() && same_topology).then(|| {
        b.pos
            .iter()
            .zip(&m.pos)
            .map(|(x, y)| (0..3).map(|k| (x[k] - y[k]).abs()).fold(0f32, f32::max))
            .fold(0f32, f32::max) as f64
    });
    // Same vertex order: per-vertex distances as % of Blender's bounding-box
    // diagonal (max, mean).
    let vertex_dist_pct = (b.pos.len() == m.pos.len() && same_topology && !b.pos.is_empty()).then(|| {
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for p in &b.pos {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k] as f64);
                hi[k] = hi[k].max(p[k] as f64);
            }
        }
        let diag = (0..3).map(|k| (hi[k] - lo[k]).powi(2)).sum::<f64>().sqrt().max(1e-300);
        let (mut max, mut sum) = (0f64, 0f64);
        for (x, y) in b.pos.iter().zip(&m.pos) {
            let d = (0..3).map(|k| (x[k] as f64 - y[k] as f64).powi(2)).sum::<f64>().sqrt();
            max = max.max(d);
            sum += d;
        }
        json!({ "max": r(max / diag * 100.0), "mean": r(sum / b.pos.len() as f64 / diag * 100.0) })
    });
    let json = json!({
        "counts": {
            "blender": { "verts": b.pos.len(), "edges": tb.edges, "faces": b.sizes.len() },
            "meshforge": { "verts": m.pos.len(), "edges": tm.edges, "faces": m.sizes.len() },
        },
        "ours_vs_blender": qrep(&q),
        "topology": { "blender": topo(&tb), "meshforge": topo(&tm) },
        "volume": vol.map(|(vb, vm, rel)| json!({ "blender": vb, "meshforge": vm, "rel_diff": r(rel) })),
        "same_vertex_order_and_faces": same_topology,
        "max_vertex_delta": max_vertex_delta,
        "vertex_dist_pct": vertex_dist_pct,
    });
    Ok(Geo {
        q,
        tb,
        tm,
        vol,
        json,
    })
}

fn closed_str(g: &Geo) -> String {
    let s = |t: &Topology| {
        if t.closed() {
            "closed".to_string()
        } else {
            format!(
                "{} bnd/{} nm/{} mis",
                t.boundary_edges, t.nonmanifold_edges, t.misoriented_edges
            )
        }
    };
    let (a, b) = (s(&g.tm), s(&g.tb));
    if a == b {
        format!("{a} both")
    } else {
        format!("ours {a}, Blender {b}")
    }
}

fn geo_summary(g: &Geo) -> String {
    let mut s = format!(
        "H {}% mean {}% · n {:.2}°/{:.2}°/{:.2}° (mean/p95/max) · {}",
        fmt_pct(g.q.hausdorff as f64 * 100.0),
        fmt_pct(g.q.mean as f64 * 100.0),
        g.q.normal_dev_mean_deg,
        g.q.normal_dev_p95_deg,
        g.q.normal_dev_max_deg,
        closed_str(g)
    );
    if let Some((_, _, rel)) = g.vol {
        s += &format!(" · vol Δ {rel:.1e}");
    }
    s
}

/// Generic verdict: match / within tolerance / differs.
fn geo_verdict(g: &Geo, t: &Tol) -> (String, Vec<String>) {
    let h = g.q.hausdorff as f64 * 100.0;
    let n = g.q.normal_dev_mean_deg as f64;
    let mut why = Vec::new();
    let topo_same = g.tb.closed() == g.tm.closed()
        && g.tb.boundary_edges == g.tm.boundary_edges
        && g.tb.nonmanifold_edges == g.tm.nonmanifold_edges;
    if !topo_same {
        why.push("closed/boundary status differs".to_string());
    }
    let vol_ok = g.vol.is_none_or(|(_, _, rel)| rel <= t.volume_rel);
    if !vol_ok {
        why.push(format!("volumes differ by more than {:.0e}", t.volume_rel));
    }
    if g.q.flipped_faces > 0 {
        why.push(format!(
            "{} of our faces face away from Blender's",
            g.q.flipped_faces
        ));
    }
    let base_ok = topo_same && vol_ok;
    let v = if base_ok && h <= t.match_h && n <= t.match_n {
        "match"
    } else if base_ok && h <= t.tol_h && n <= t.tol_n {
        why.push(format!(
            "H {}% <= {}%, normal mean {n:.3}° <= {}°",
            fmt_pct(h),
            t.tol_h,
            t.tol_n
        ));
        "within tolerance"
    } else {
        if h > t.tol_h {
            why.push(format!("H {}% > {}%", fmt_pct(h), t.tol_h));
        }
        if n > t.tol_n {
            why.push(format!("normal mean {n:.3}° > {}°", t.tol_n));
        }
        "differs"
    };
    (v.to_string(), why)
}

// ---------------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------------

/// The case input: meshforge-bench's `<case>.input.mfbq`, or for `obj_file`
/// inputs the repository file (positions and polygons, as both benches read it).
fn input(case: &Value, mdir: &Path, root: &Path) -> Result<MeshFile, String> {
    let name = case["name"].as_str().unwrap_or("?");
    if case["input"]["generator"].as_str() == Some("obj_file") {
        let path = root.join(case["input"]["params"]["path"].as_str().unwrap_or(""));
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut f = MeshFile::default();
        for line in text.lines() {
            let mut it = line.split_whitespace();
            match it.next() {
                Some("v") => {
                    let c: Vec<f64> = it.take(3).filter_map(|x| x.parse().ok()).collect();
                    if c.len() != 3 {
                        return Err(format!("{}: short v line", path.display()));
                    }
                    f.pos.push([c[0] as f32, c[1] as f32, c[2] as f32]);
                }
                Some("f") => {
                    let n = f.pos.len() as i64;
                    let mut k = 0;
                    for w in it {
                        let i: i64 = w
                            .split('/')
                            .next()
                            .unwrap_or("")
                            .parse()
                            .map_err(|e| format!("{}: {e}", path.display()))?;
                        f.corners.push((if i < 0 { n + i } else { i - 1 }) as u32);
                        k += 1;
                    }
                    f.sizes.push(k);
                }
                _ => {}
            }
        }
        return Ok(f);
    }
    load(&mdir.join(format!("{name}.input.mfbq")))
}

// ---------------------------------------------------------------------------
// UV cases
// ---------------------------------------------------------------------------

/// The UVs of `f` in the corner order of `inp` (each face may start at a
/// different corner; faces must be the input's, in order).
fn uvs_in_input_order(inp: &MeshFile, f: &MeshFile) -> Result<Vec<[f32; 2]>, String> {
    let uv = f.uvs.as_ref().ok_or("no UVs in the result file")?;
    if f.sizes != inp.sizes {
        return Err("UV result does not have the input's faces".into());
    }
    let mut out = vec![[0f32; 2]; inp.corners.len()];
    let mut start = 0usize;
    for &s in &inp.sizes {
        let s = s as usize;
        let a = &inp.corners[start..start + s];
        let b = &f.corners[start..start + s];
        let rot = (0..s)
            .find(|&k| (0..s).all(|i| b[(i + k) % s] == a[i]))
            .ok_or("UV result changed a face's corners")?;
        for i in 0..s {
            out[start + i] = uv[start + (i + rot) % s];
        }
        start += s;
    }
    Ok(out)
}

/// What a UV case is judged on (`uv_case`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum UvKind {
    /// Smart UV Project / auto unwrap: everything, packing included.
    Unwrap,
    /// Unwrap at the artist seams: everything, packing included.
    Seams,
    /// Re-unwrap with pins: also the pinned UVs must not move.
    Pins,
    /// Minimize Stretch: stretch, flips and overlap (no packing).
    Relax,
    /// Lightmap pack: no overlap, packing, smallest gap between charts.
    Lightmap,
    /// Align rotation: axis alignment of UV edges; stretch unchanged.
    Align,
    /// Texel density equalised: spread of island densities.
    Texel,
    /// UDIM pack: faces never span tiles; per-tile efficiency.
    Udim,
}

/// Overlap between different UV islands (faces joined across edges whose
/// corners carry identical UVs on both sides), per tile at `res`² texel
/// centres over every tile used: (texels covered by two or more islands,
/// texels covered). An island folding over itself (an artist's mirrored or
/// folded triangles) does not count: packing can only add overlap between
/// islands.
fn island_overlap(f: &MeshFile, res: usize) -> (usize, usize) {
    let uv = f.uvs.as_ref().expect("uvs");
    let offs = f.offsets();
    let nf = f.sizes.len();
    let mut face_of = vec![0usize; f.corners.len()];
    for fi in 0..nf {
        face_of[offs[fi] as usize..offs[fi + 1] as usize].fill(fi);
    }
    // Directed edge (a, b) -> its corners (at a, at b).
    let mut directed: std::collections::HashMap<(u32, u32), (usize, usize)> = Default::default();
    for fi in 0..nf {
        let (s0, s1) = (offs[fi] as usize, offs[fi + 1] as usize);
        for c in s0..s1 {
            let d = if c + 1 == s1 { s0 } else { c + 1 };
            directed.insert((f.corners[c], f.corners[d]), (c, d));
        }
    }
    let mut parent: Vec<usize> = (0..nf).collect();
    fn find(p: &mut [usize], mut x: usize) -> usize {
        while p[x] != x {
            p[x] = p[p[x]];
            x = p[x];
        }
        x
    }
    let bits = |p: [f32; 2]| p.map(f32::to_bits);
    for (&(a, b), &(ca, cb)) in &directed {
        if a > b {
            continue;
        }
        let Some(&(rb, ra)) = directed.get(&(b, a)) else {
            continue;
        };
        // (b, a)'s corners: rb at b, ra at a.
        if bits(uv[ca]) == bits(uv[ra]) && bits(uv[cb]) == bits(uv[rb]) {
            let (x, y) = (find(&mut parent, face_of[ca]), find(&mut parent, face_of[rb]));
            if x != y {
                parent[x.max(y)] = x.min(y);
            }
        }
    }
    // Per tile: the first island covering each texel centre (u32::MAX if
    // none); another island there marks the texel overlapped.
    type Grid = (Vec<u32>, Vec<bool>);
    let r = res as f64;
    let mut grids: std::collections::BTreeMap<(i64, i64), Grid> = Default::default();
    let side = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| {
        (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])
    };
    for fi in 0..nf {
        let isl = find(&mut parent, fi) as u32;
        let (s0, s1) = (offs[fi] as usize, offs[fi + 1] as usize);
        // v up, as the UDIM tiles are numbered.
        let q = |c: usize| [uv[c][0] as f64, 1.0 - uv[c][1] as f64];
        for k in s0 + 1..s1.saturating_sub(1) {
            let mut t = [q(s0), q(k), q(k + 1)];
            let o = side(t[0], t[1], t[2]);
            if o == 0.0 || !o.is_finite() {
                continue;
            }
            if o < 0.0 {
                t.swap(1, 2);
            }
            let tile = (
                ((t[0][0] + t[1][0] + t[2][0]) / 3.0).floor() as i64,
                ((t[0][1] + t[1][1] + t[2][1]) / 3.0).floor() as i64,
            );
            let (gx, gy) = (tile.0 as f64, tile.1 as f64);
            let (g, over) = grids
                .entry(tile)
                .or_insert_with(|| (vec![u32::MAX; res * res], vec![false; res * res]));
            let lo = |k: usize| t.iter().map(|p| p[k]).fold(f64::INFINITY, f64::min);
            let hi = |k: usize| t.iter().map(|p| p[k]).fold(f64::NEG_INFINITY, f64::max);
            let ix0 = ((lo(0) - gx) * r - 0.5).ceil().max(0.0) as usize;
            let iy0 = ((lo(1) - gy) * r - 0.5).ceil().max(0.0) as usize;
            let ix1 = (((hi(0) - gx) * r - 0.5).floor().min(r - 1.0)).max(-1.0);
            let iy1 = (((hi(1) - gy) * r - 0.5).floor().min(r - 1.0)).max(-1.0);
            if ix1 < 0.0 || iy1 < 0.0 {
                continue;
            }
            for iy in iy0..=iy1 as usize {
                let y = gy + (iy as f64 + 0.5) / r;
                for ix in ix0..=ix1 as usize {
                    let c = [gx + (ix as f64 + 0.5) / r, y];
                    if side(t[0], t[1], c) > 0.0
                        && side(t[1], t[2], c) > 0.0
                        && side(t[2], t[0], c) > 0.0
                    {
                        let i = iy * res + ix;
                        if g[i] == u32::MAX {
                            g[i] = isl;
                        } else if g[i] != isl {
                            over[i] = true;
                        }
                    }
                }
            }
        }
    }
    let (mut n_over, mut n_cov) = (0, 0);
    for (g, over) in grids.values() {
        n_cov += g.iter().filter(|&&x| x != u32::MAX).count();
        n_over += over.iter().filter(|&&x| x).count();
    }
    (n_over, n_cov)
}

/// UDIM numbers: faces whose corners lie in more than one tile, tiles
/// used, and the mean UV area per used tile (v up: stored v is down).
fn udim_numbers(f: &MeshFile) -> (usize, usize, f64) {
    let uv = f.uvs.as_ref().expect("uvs");
    let offs = f.offsets();
    let tile = |p: [f32; 2]| {
        let (u, v) = (p[0] as f64, 1.0 - p[1] as f64);
        ((u - 1e-6).floor() as i64, (v - 1e-6).floor() as i64)
    };
    let mut crossing = 0;
    let mut area: std::collections::BTreeMap<(i64, i64), f64> = Default::default();
    for fi in 0..f.sizes.len() {
        let (s0, s1) = (offs[fi] as usize, offs[fi + 1] as usize);
        let t0 = tile(uv[s0]);
        if (s0..s1).any(|c| tile(uv[c]) != t0) {
            crossing += 1;
        }
        let mut a = 0.0;
        for k in s0 + 1..s1.saturating_sub(1) {
            let (p, q, r) = (uv[s0], uv[k], uv[k + 1]);
            a += 0.5
                * (((q[0] - p[0]) * (r[1] - p[1]) - (r[0] - p[0]) * (q[1] - p[1])) as f64).abs();
        }
        *area.entry(t0).or_default() += a;
    }
    let n = area.len();
    let mean = if n > 0 {
        area.values().sum::<f64>() / n as f64
    } else {
        0.0
    };
    (crossing, n, mean)
}

/// Length-weighted mean of `|sin 2θ|` over the UV edges of every face
/// (θ: the edge's angle to the u axis): 0 when every edge follows an axis.
fn misalignment(f: &MeshFile) -> f64 {
    let uv = f.uvs.as_ref().expect("uvs");
    let offs = f.offsets();
    let (mut num, mut den) = (0.0f64, 0.0f64);
    for fi in 0..f.sizes.len() {
        let (s0, s1) = (offs[fi] as usize, offs[fi + 1] as usize);
        for c in s0..s1 {
            let d = if c + 1 < s1 { c + 1 } else { s0 };
            let (dx, dy) = ((uv[d][0] - uv[c][0]) as f64, (uv[d][1] - uv[c][1]) as f64);
            let l = (dx * dx + dy * dy).sqrt();
            if l > 0.0 {
                num += l * (2.0 * dy.atan2(dx)).sin().abs();
                den += l;
            }
        }
    }
    if den > 0.0 {
        num / den
    } else {
        0.0
    }
}

/// Smallest gap between two different charts, in texels of a `res`²
/// raster: charts (faces joined where corner UVs agree) are rasterised at
/// texel centres, then every covered texel looks up to `R` texels away
/// (Chebyshev) for a texel of another chart. `R` (16) if none is closer.
fn min_chart_gap(f: &MeshFile, res: usize) -> Result<usize, String> {
    const R: usize = 16;
    let uv = f.uvs.as_ref().ok_or("no UVs")?;
    let offs = f.offsets();
    // Charts: union faces across edges whose corner UVs agree.
    let nf = f.sizes.len();
    let mut parent: Vec<usize> = (0..nf).collect();
    fn find(p: &mut [usize], mut x: usize) -> usize {
        while p[x] != x {
            p[x] = p[p[x]];
            x = p[x];
        }
        x
    }
    let key = |c: usize| (uv[c][0].to_bits(), uv[c][1].to_bits());
    let mut edges: std::collections::HashMap<(u32, u32), (usize, usize, usize)> =
        std::collections::HashMap::new();
    for fi in 0..nf {
        let (s0, s1) = (offs[fi] as usize, offs[fi + 1] as usize);
        let n = s1 - s0;
        for k in 0..n {
            let (ca, cb) = (s0 + k, s0 + (k + 1) % n);
            let (a, b) = (f.corners[ca], f.corners[cb]);
            if let Some(&(g, ga, gb)) = edges.get(&(b, a)) {
                // The twin runs b -> a: corner gb is at a, ga at b.
                if key(ca) == key(gb) && key(cb) == key(ga) {
                    let (x, y) = (find(&mut parent, fi), find(&mut parent, g));
                    parent[x] = y;
                }
            } else {
                edges.insert((a, b), (fi, ca, cb));
            }
        }
    }
    let mut grid = vec![u32::MAX; res * res];
    for fi in 0..nf {
        let id = find(&mut parent, fi) as u32;
        let (s0, s1) = (offs[fi] as usize, offs[fi + 1] as usize);
        for k in 1..(s1 - s0).saturating_sub(1) {
            let t = [s0, s0 + k, s0 + k + 1].map(|c| {
                let p = uv[c];
                [p[0] as f64 * res as f64, (1.0 - p[1] as f64) * res as f64]
            });
            let lo = |i: usize| t.iter().map(|p| p[i]).fold(f64::INFINITY, f64::min);
            let hi = |i: usize| t.iter().map(|p| p[i]).fold(f64::NEG_INFINITY, f64::max);
            let cl = |x: f64| (x.max(0.0) as usize).min(res - 1);
            let area = (t[1][0] - t[0][0]) * (t[2][1] - t[0][1])
                - (t[2][0] - t[0][0]) * (t[1][1] - t[0][1]);
            if area == 0.0 {
                continue;
            }
            for y in cl(lo(1).floor())..=cl(hi(1).ceil()) {
                for x in cl(lo(0).floor())..=cl(hi(0).ceil()) {
                    let q = [x as f64 + 0.5, y as f64 + 0.5];
                    let e = |a: [f64; 2], b: [f64; 2]| {
                        ((b[0] - a[0]) * (q[1] - a[1]) - (b[1] - a[1]) * (q[0] - a[0]))
                            * area.signum()
                    };
                    if e(t[0], t[1]) >= 0.0 && e(t[1], t[2]) >= 0.0 && e(t[2], t[0]) >= 0.0 {
                        grid[y * res + x] = id;
                    }
                }
            }
        }
    }
    let mut best = R;
    for y in 0..res {
        for x in 0..res {
            let id = grid[y * res + x];
            if id == u32::MAX {
                continue;
            }
            let r = best.saturating_sub(1);
            for yy in y.saturating_sub(r)..=(y + r).min(res - 1) {
                for xx in x.saturating_sub(r)..=(x + r).min(res - 1) {
                    let o = grid[yy * res + xx];
                    if o != u32::MAX && o != id {
                        let d = (xx as isize - x as isize)
                            .unsigned_abs()
                            .max((yy as isize - y as isize).unsigned_abs());
                        best = best.min(d);
                    }
                }
            }
        }
    }
    Ok(best)
}

fn uv_case(
    inp: &MeshFile,
    b: &MeshFile,
    m: &MeshFile,
) -> Result<(Value, String, String, Vec<String>), String> {
    uv_case_kind(inp, b, m, UvKind::Unwrap, None)
}

/// Largest UV move of the pinned corners (`pins`: (face, corner) pairs in
/// the input's order), against the input's UVs.
fn pin_moves(inp: &MeshFile, uv: &[[f32; 2]], pins: &[[usize; 2]]) -> Result<(f64, usize), String> {
    let iuv = inp.uvs.as_ref().ok_or("the input file has no UVs")?;
    let offs = inp.offsets();
    let (mut worst, mut moved) = (0.0f64, 0usize);
    for &[f, k] in pins {
        let c = *offs.get(f).ok_or("pin face out of range")? as usize + k;
        let (a, b) = (iuv[c], uv[c]);
        let d = ((a[0] - b[0]) as f64)
            .abs()
            .max(((a[1] - b[1]) as f64).abs());
        if d > 0.0 {
            moved += 1;
        }
        worst = worst.max(d);
    }
    Ok((worst, moved))
}

fn uv_case_kind(
    inp: &MeshFile,
    b: &MeshFile,
    m: &MeshFile,
    kind: UvKind,
    pins: Option<&[[usize; 2]]>,
) -> Result<(Value, String, String, Vec<String>), String> {
    let mut mb = inp.clone();
    mb.uvs = Some(uvs_in_input_order(inp, b)?);
    let mut mm = inp.clone();
    mm.uvs = Some(uvs_in_input_order(inp, m)?);
    let measure = |f: &MeshFile| -> Result<meshforge::uv::UvMetrics, String> {
        meshforge::uv::measure(&f.to_mesh(&f.pos)?, meshforge::attr::UV0)
            .ok_or("no uv layer".into())
    };
    let (qb, qm) = (measure(&mb)?, measure(&mm)?);
    // The input's own UVs (relax and pin cases start from them).
    let qi = match (&inp.uvs, kind) {
        (Some(_), UvKind::Relax | UvKind::Pins | UvKind::Align | UvKind::Texel | UvKind::Udim) => {
            Some(measure(inp)?)
        }
        _ => None,
    };
    let j = |q: &meshforge::uv::UvMetrics| {
        json!({
            "charts": q.charts, "l2_stretch": r(q.l2_stretch), "max_stretch": r(q.max_stretch),
            "p99_stretch": r(q.p99_stretch), "angle_distortion_deg": r(q.angle_distortion_deg),
            "flipped": q.flipped, "uv_degenerate": q.uv_degenerate, "overlap": r(q.overlap),
            "pack_efficiency": r(q.pack_efficiency), "out_of_bounds": q.out_of_bounds,
            "seam_length": r(q.seam_length),
        })
    };
    let mut metrics = json!({
        "geometry": "unchanged by both (topology checked against the input)",
        "uv": { "blender": j(&qb), "meshforge": j(&qm) },
    });
    if let Some(qi) = &qi {
        metrics["uv"]["input"] = j(qi);
    }
    if kind == UvKind::Udim {
        let (xb, nb, eb) = udim_numbers(&mb);
        let (xm, nm, em) = udim_numbers(&mm);
        let ni = if inp.uvs.is_some() {
            udim_numbers(inp).1
        } else {
            0
        };
        let (ob, cb) = island_overlap(&mb, 1024);
        let (om, cm) = island_overlap(&mm, 1024);
        let frac = |o: usize, c: usize| if c > 0 { o as f64 / c as f64 } else { 0.0 };
        metrics["udim"] = json!({
            "input_tiles": ni,
            "island_overlap": { "blender": r(frac(ob, cb)), "meshforge": r(frac(om, cm)) },
            "blender": { "crossing_faces": xb, "tiles": nb, "mean_tile_efficiency": r(eb) },
            "meshforge": { "crossing_faces": xm, "tiles": nm, "mean_tile_efficiency": r(em) },
        });
    }
    if kind == UvKind::Texel {
        let cv = |f: &MeshFile| -> Result<f64, String> {
            Ok(
                meshforge::uv::texel_density(&f.to_mesh(&f.pos)?, meshforge::attr::UV0)
                    .map_err(|e| e.to_string())?
                    .cv,
            )
        };
        metrics["texel_cv"] = json!({
            "blender": r(cv(&mb)?), "meshforge": r(cv(&mm)?), "input": r(cv(inp)?),
        });
    }
    if kind == UvKind::Align {
        metrics["misalignment"] = json!({
            "blender": r(misalignment(&mb)), "meshforge": r(misalignment(&mm)), "input": r(misalignment(inp)),
        });
    }
    if kind == UvKind::Lightmap {
        let (gb, gm) = (min_chart_gap(&mb, 1024)?, min_chart_gap(&mm, 1024)?);
        metrics["min_gap_texels_1024"] = json!({ "blender": gb, "meshforge": gm });
    }
    let pinned = match pins {
        Some(p) => {
            let (wb, nb) = pin_moves(inp, mb.uvs.as_ref().expect("set"), p)?;
            let (wm, nm) = pin_moves(inp, mm.uvs.as_ref().expect("set"), p)?;
            metrics["pins"] = json!({
                "pinned_corners": p.len(),
                "blender": { "moved": nb, "max_move": wb },
                "meshforge": { "moved": nm, "max_move": wm },
            });
            Some(((wb, nb), (wm, nm)))
        }
        None => None,
    };
    let mut summary = format!(
        "L2 {:.4} vs {:.4} · max {:.2} vs {:.2} · flips {} vs {} · overlap {:.2}% vs {:.2}% · pack {:.1}% vs {:.1}% · charts {} vs {} (ours vs Blender)",
        qm.l2_stretch, qb.l2_stretch, qm.max_stretch, qb.max_stretch, qm.flipped, qb.flipped,
        qm.overlap * 100.0, qb.overlap * 100.0, qm.pack_efficiency * 100.0, qb.pack_efficiency * 100.0,
        qm.charts, qb.charts
    );
    if let Some(qi) = &qi {
        summary += &format!(" · input L2 {:.4}", qi.l2_stretch);
    }
    if let Some(((wb, nb), (wm, nm))) = pinned {
        summary += &format!(" · pins moved {nm} (max {wm:.1e}) vs {nb} (max {wb:.1e})");
    }
    let mut worse = Vec::new();
    if kind == UvKind::Udim {
        let u = &metrics["udim"];
        let g = |w: &str, k: &str| u[w][k].as_f64().unwrap_or(0.0);
        summary += &format!(
            " · tiles {} vs {} · crossing faces {} vs {} · mean tile efficiency {:.1}% vs {:.1}%",
            g("meshforge", "tiles"),
            g("blender", "tiles"),
            g("meshforge", "crossing_faces"),
            g("blender", "crossing_faces"),
            100.0 * g("meshforge", "mean_tile_efficiency"),
            100.0 * g("blender", "mean_tile_efficiency")
        );
        let io = &u["island_overlap"];
        let (iob, iom) = (
            io["blender"].as_f64().unwrap_or(0.0),
            io["meshforge"].as_f64().unwrap_or(0.0),
        );
        summary += &format!(
            " · overlap between islands {:.3}% vs {:.3}%",
            100.0 * iom,
            100.0 * iob
        );
        if iom > iob + 1e-6 {
            worse.push(format!(
                "overlap between islands {:.3}% > Blender's {:.3}%",
                100.0 * iom,
                100.0 * iob
            ));
        }
        // Keep: every island stays in the tile it is in.
        let ni = u["input_tiles"].as_f64().unwrap_or(0.0);
        summary += &format!(" · input tiles {ni}");
        if ni > 0.0 && g("meshforge", "tiles") != ni {
            worse.push(format!(
                "{} tiles used, the input has {ni}",
                g("meshforge", "tiles")
            ));
        }
        if g("meshforge", "crossing_faces") > 0.0 {
            worse.push(format!(
                "{} faces span two tiles",
                g("meshforge", "crossing_faces")
            ));
        }
        // Efficiency is reported, not judged: headless Blender packs one
        // tile, ours fills the tiles at one shared texel density.
    }
    if kind == UvKind::Texel {
        let c = &metrics["texel_cv"];
        let (cb, cm) = (
            c["blender"].as_f64().unwrap_or(0.0),
            c["meshforge"].as_f64().unwrap_or(0.0),
        );
        summary += &format!(
            " · texel CV {cm:.4} vs {cb:.4} (input {:.4})",
            c["input"].as_f64().unwrap_or(0.0)
        );
        if cm > cb + 1e-4 {
            worse.push(format!("texel CV {cm:.4} > Blender's {cb:.4}"));
        }
    }
    if kind == UvKind::Align {
        let a = &metrics["misalignment"];
        let (ab, am) = (
            a["blender"].as_f64().unwrap_or(0.0),
            a["meshforge"].as_f64().unwrap_or(0.0),
        );
        summary += &format!(
            " · misalignment {am:.4} vs {ab:.4} (input {:.4})",
            a["input"].as_f64().unwrap_or(0.0)
        );
        if am > ab + 1e-4 {
            worse.push(format!("misalignment {am:.4} > Blender's {ab:.4}"));
        }
    }
    if kind == UvKind::Lightmap {
        let g = &metrics["min_gap_texels_1024"];
        let (gb, gm) = (
            g["blender"].as_u64().unwrap_or(0),
            g["meshforge"].as_u64().unwrap_or(0),
        );
        summary += &format!(" · min gap {gm} vs {gb} texels at 1024²");
        if gm < gb {
            worse.push(format!("smallest chart gap {gm} < Blender's {gb} texels"));
        }
        if qm.overlap > 0.0 {
            worse.push(format!("overlap {:.4}% (must be 0)", qm.overlap * 100.0));
        }
    }
    if let Some(((wb, _), (wm, _))) = pinned {
        if wm > wb {
            worse.push(format!("pinned UVs moved {wm:.2e} > Blender's {wb:.2e}"));
        }
    }
    // Align rotation moves islands rigidly, so stretch is the input's: it
    // is judged against the input. L2 keeps the usual 0.1%; the max gets
    // room for float32 rounding of the artist UVs' worst sliver (its
    // stretch is in the tens of thousands, where rounding one corner moves
    // it by a few tenths of a percent; Blender's moves the same way).
    // UDIM: Blender's headless row is a one-tile pack (README), so the
    // stretch reference is the input too (packing moves islands rigidly and
    // scales all of them by one factor; it must not stretch them).
    let (ref_l2, ref_max, max_tol, against) = match (kind, &qi) {
        (UvKind::Align, Some(qi)) => (qi.l2_stretch, qi.max_stretch, 1.005, "the input's"),
        (UvKind::Udim, Some(qi)) => (qi.l2_stretch, qi.max_stretch, 1.001, "the input's"),
        _ => (qb.l2_stretch, qb.max_stretch, 1.001, "Blender's"),
    };
    if qm.l2_stretch > ref_l2 * 1.001 {
        worse.push(format!(
            "L2 stretch {:.4} > {against} {:.4}",
            qm.l2_stretch, ref_l2
        ));
    }
    if qm.max_stretch > ref_max * max_tol {
        worse.push(format!(
            "max stretch {:.3} > {against} {:.3}",
            qm.max_stretch, ref_max
        ));
    }
    // Relax: an artist's mirrored triangles are deliberate (mirrored
    // texture reuse), so relaxing must not add flips (ours <= the input's);
    // unfolding them is not credited (Blender's Minimize Stretch unfolds
    // some at the cost of stretch, which the L2 / max checks see).
    match (kind, &qi) {
        (UvKind::Relax | UvKind::Align | UvKind::Texel | UvKind::Udim, Some(qi)) => {
            if qm.flipped > qi.flipped {
                worse.push(format!("flips {} > the input's {}", qm.flipped, qi.flipped));
            }
        }
        _ => {
            if qm.flipped > qb.flipped {
                worse.push(format!("flips {} > {}", qm.flipped, qb.flipped));
            }
        }
    }
    // UDIM: overlap is judged between different islands only (above): the
    // artist islands fold over themselves, and the unit-square raster sees
    // only tile 1001 of ours against all of Blender's one tile.
    if qm.overlap > qb.overlap + 1e-4 && kind != UvKind::Udim {
        worse.push(format!(
            "overlap {:.3}% > {:.3}%",
            qm.overlap * 100.0,
            qb.overlap * 100.0
        ));
    }
    // Relax keeps islands where they were, and pinned charts stay where the
    // pins are: neither is judged on the unit square or on packing.
    if qm.out_of_bounds > 0 && matches!(kind, UvKind::Unwrap | UvKind::Seams | UvKind::Lightmap) {
        worse.push(format!("{} UVs outside [0,1]²", qm.out_of_bounds));
    }
    if qm.pack_efficiency < qb.pack_efficiency
        && matches!(kind, UvKind::Unwrap | UvKind::Seams | UvKind::Lightmap)
    {
        worse.push(format!(
            "pack efficiency {:.1}% < {:.1}%",
            qm.pack_efficiency * 100.0,
            qb.pack_efficiency * 100.0
        ));
    }
    let mut notes = Vec::new();
    let v = if worse.is_empty() {
        notes.insert(
            0,
            match kind {
                UvKind::Unwrap => "stretch, packing, flips and overlap no worse than Smart UV Project; charts differ by design",
                UvKind::Seams => "stretch, packing, flips and overlap no worse than Blender's Unwrap at the same seams",
                UvKind::Pins => "pinned UVs held at least as well as Blender's, stretch, flips and overlap no worse",
                UvKind::Udim => "the input's tiles, no face spans two tiles, stretch and flips no worse than the input's, overlap between different islands no worse than Blender's (its headless Pack Islands packs one tile: efficiency reported only)",
                UvKind::Texel => "texel-density spread no worse than Blender's Average Islands Scale; stretch no worse; no flips added",
                UvKind::Align => "islands at least as axis-aligned as Blender's Align Rotation; stretch no worse; no flips added",
                UvKind::Lightmap => "no overlap; packing, smallest chart gap, stretch and flips no worse than Blender's Lightmap Pack",
                UvKind::Relax => "stretch and overlap after relaxing no worse than Blender's Minimize Stretch; no flips added to the input's",
            }
            .into(),
        );
        "within tolerance"
    } else {
        notes.extend(worse);
        "differs"
    };
    Ok((metrics, summary, v.into(), notes))
}

// ---------------------------------------------------------------------------
// Vertex normals
// ---------------------------------------------------------------------------

/// f64 angle-weighted vertex normals (Thürmer & Wüthrich 1998): Newell face
/// normals, corner angles by atan2(|a x b|, a . b); the unnormalised sum and
/// the sum of angles per vertex (same as bench-blender/normals_accuracy.py).
fn reference_normals(f: &MeshFile) -> (Vec<[f64; 3]>, Vec<f64>) {
    let p = |i: u32| f.pos[i as usize].map(|x| x as f64);
    let mut acc = vec![[0f64; 3]; f.pos.len()];
    let mut angsum = vec![0f64; f.pos.len()];
    for face in f.faces() {
        let k = face.len();
        let mut n = [0f64; 3];
        for i in 0..k {
            let (a, b) = (p(face[i]), p(face[(i + 1) % k]));
            n[0] += (a[1] - b[1]) * (a[2] + b[2]);
            n[1] += (a[2] - b[2]) * (a[0] + b[0]);
            n[2] += (a[0] - b[0]) * (a[1] + b[1]);
        }
        let ln = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if ln <= 0.0 {
            continue;
        }
        let n = n.map(|x| x / ln);
        for i in 0..k {
            let c = p(face[i]);
            let a = sub(p(face[(i + 1) % k]), c);
            let b = sub(p(face[(i + k - 1) % k]), c);
            let ang = len(cross(a, b)).atan2(dot(a, b));
            let v = face[i] as usize;
            for d in 0..3 {
                acc[v][d] += n[d] * ang;
            }
            angsum[v] += ang;
        }
    }
    (acc, angsum)
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn len(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}
fn angle_deg(a: [f64; 3], b: [f64; 3]) -> f64 {
    len(cross(a, b)).atan2(dot(a, b)).to_degrees()
}

/// mean, p99, max of a list of angles.
fn stats(mut v: Vec<f64>) -> Value {
    if v.is_empty() {
        return json!(null);
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let mean = v.iter().sum::<f64>() / v.len() as f64;
    let p99 = v[(v.len() * 99 / 100).min(v.len() - 1)];
    json!({ "mean_deg": r(mean), "p99_deg": r(p99), "max_deg": r(v[v.len() - 1]), "n": v.len() })
}

fn normals_case(
    b: &MeshFile,
    m: &MeshFile,
    t: &Tol,
) -> Result<(Value, String, String, Vec<String>), String> {
    if b.pos != m.pos || b.sizes != m.sizes {
        return Err("vertex_normals: the two meshes differ (positions or faces)".into());
    }
    let nb = b.normals.as_ref().ok_or("Blender file has no normals")?;
    let nm = m.normals.as_ref().ok_or("meshforge file has no normals")?;
    let (acc, _) = reference_normals(m);
    let f64v = |n: &[f32; 3]| n.map(|x| x as f64);
    let (mut eb, mut em, mut ebm) = (Vec::new(), Vec::new(), Vec::new());
    let mut skipped = 0;
    for v in 0..acc.len() {
        if len(acc[v]) < 1e-3 {
            skipped += 1;
            continue;
        }
        let (b, m) = (f64v(&nb[v]), f64v(&nm[v]));
        eb.push(angle_deg(acc[v], b));
        em.push(angle_deg(acc[v], m));
        ebm.push(angle_deg(m, b));
    }
    let (sb, sm, sbm) = (stats(eb), stats(em), stats(ebm));
    let g = |s: &Value, k: &str| s[k].as_f64().unwrap_or(f64::NAN);
    let summary = format!(
        "vs f64 ref: ours mean {:.1e}° p99 {:.1e}° max {:.1e}°; Blender mean {:.1e}° p99 {:.1e}° max {:.1e}° · ours vs Blender max {:.1e}°",
        g(&sm, "mean_deg"), g(&sm, "p99_deg"), g(&sm, "max_deg"),
        g(&sb, "mean_deg"), g(&sb, "p99_deg"), g(&sb, "max_deg"),
        g(&sbm, "max_deg")
    );
    let metrics = json!({
        "vs_f64_reference": { "meshforge": sm, "blender": sb },
        "ours_vs_blender": sbm,
        "skipped_vertices": skipped,
        "same_positions_and_faces": true,
    });
    let mut notes = Vec::new();
    let v = if g(&sbm, "max_deg") <= t.vn_max {
        "match"
    } else if g(&sm, "max_deg") <= g(&sb, "max_deg").max(t.vn_max) * 2.0 {
        notes.push("ours no further from the f64 reference than Blender (max within 2x)".into());
        "within tolerance"
    } else {
        notes.push("ours further from the f64 reference than Blender".into());
        "differs"
    };
    Ok((metrics, summary, v.into(), notes))
}

// ---------------------------------------------------------------------------
// glTF export
// ---------------------------------------------------------------------------

struct Glb {
    bytes: usize,
    pos: Vec<[f32; 3]>,
    nrm: Option<Vec<[f32; 3]>>,
    idx: Vec<u32>,
}

/// Reads positions, normals and indices of every mesh primitive of a .glb
/// (our own reader, independent of meshforge's importer).
fn read_glb(b: &[u8]) -> Result<Glb, String> {
    if b.len() < 20 || &b[0..4] != b"glTF" {
        return Err("not a glb".into());
    }
    let u = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]) as usize;
    let jlen = u(12);
    let doc: Value = serde_json::from_slice(&b[20..20 + jlen]).map_err(|e| e.to_string())?;
    let bin_start = 20 + jlen + 8;
    let bin = b
        .get(bin_start..bin_start + u(20 + jlen))
        .ok_or("no BIN chunk")?;
    let acc = |i: u64| -> Result<(Vec<f64>, usize), String> {
        let a = &doc["accessors"][i as usize];
        let bv = &doc["bufferViews"][a["bufferView"].as_u64().ok_or("sparse accessor")? as usize];
        let count = a["count"].as_u64().unwrap_or(0) as usize;
        let comps = match a["type"].as_str() {
            Some("SCALAR") => 1,
            Some("VEC2") => 2,
            Some("VEC3") => 3,
            Some("VEC4") => 4,
            t => return Err(format!("accessor type {t:?}")),
        };
        let (csize, read): (usize, fn(&[u8]) -> f64) = match a["componentType"].as_u64() {
            Some(5126) => (4, |s| f32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f64),
            Some(5125) => (4, |s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f64),
            Some(5123) => (2, |s| u16::from_le_bytes([s[0], s[1]]) as f64),
            Some(5121) => (1, |s| s[0] as f64),
            c => return Err(format!("component type {c:?}")),
        };
        let off = bv["byteOffset"].as_u64().unwrap_or(0) as usize
            + a["byteOffset"].as_u64().unwrap_or(0) as usize;
        let stride = bv["byteStride"]
            .as_u64()
            .map_or(csize * comps, |s| s as usize);
        let mut out = Vec::with_capacity(count * comps);
        for e in 0..count {
            for c in 0..comps {
                let o = off + e * stride + c * csize;
                out.push(read(bin.get(o..o + csize).ok_or("accessor out of range")?));
            }
        }
        Ok((out, comps))
    };
    let mut g = Glb {
        bytes: b.len(),
        pos: Vec::new(),
        nrm: Some(Vec::new()),
        idx: Vec::new(),
    };
    for mesh in doc["meshes"].as_array().into_iter().flatten() {
        for prim in mesh["primitives"].as_array().into_iter().flatten() {
            if prim["mode"].as_u64().unwrap_or(4) != 4 {
                return Err("non-triangle primitive".into());
            }
            let base = g.pos.len() as u32;
            let (p, _) = acc(prim["attributes"]["POSITION"]
                .as_u64()
                .ok_or("no POSITION")?)?;
            let n = p.len() / 3;
            g.pos.extend(
                p.chunks_exact(3)
                    .map(|c| [c[0] as f32, c[1] as f32, c[2] as f32]),
            );
            match (prim["attributes"]["NORMAL"].as_u64(), g.nrm.as_mut()) {
                (Some(i), Some(out)) => {
                    let (q, _) = acc(i)?;
                    out.extend(
                        q.chunks_exact(3)
                            .map(|c| [c[0] as f32, c[1] as f32, c[2] as f32]),
                    );
                }
                _ => g.nrm = None,
            }
            match prim["indices"].as_u64() {
                Some(i) => g.idx.extend(acc(i)?.0.iter().map(|&x| base + x as u32)),
                None => g.idx.extend(base..base + n as u32),
            }
        }
    }
    Ok(g)
}

type PosMap = fn([f32; 3]) -> [f32; 3];

/// glTF (Y up) back to a Z-up frame: (x, y, z) -> (x, -z, y).
fn from_y_up(p: [f32; 3]) -> [f32; 3] {
    [p[0], -p[2], p[1]]
}

struct GlbCheck {
    json: Value,
    q: QualityReport,
    pos_err: Option<f64>,
    nrm_err: Option<f64>,
    tris: Vec<[u32; 3]>,
    axis: &'static str,
    counts: (usize, usize),
}

fn check_glb(
    bytes: &[u8],
    inp: &MeshFile,
    inp_mesh: &Mesh,
    ref_n: &[[f64; 3]],
    samples: usize,
) -> Result<GlbCheck, String> {
    let g = read_glb(bytes)?;
    // Which frame: as-is, or Blender's Z-up -> Y-up conversion undone.
    let err = |map: fn([f32; 3]) -> [f32; 3]| -> Option<f64> {
        (g.pos.len() == inp.pos.len()).then(|| {
            g.pos
                .iter()
                .zip(&inp.pos)
                .map(|(a, b)| {
                    let a = map(*a);
                    (0..3).map(|k| (a[k] - b[k]).abs()).fold(0f32, f32::max) as f64
                })
                .fold(0f64, f64::max)
        })
    };
    let id: fn([f32; 3]) -> [f32; 3] = |p| p;
    let (e_id, e_y) = (err(id), err(from_y_up));
    let (axis, map, pos_err): (&'static str, PosMap, Option<f64>) = match (e_id, e_y) {
        (Some(a), Some(b)) if b < a => ("Z-up converted to Y-up (x, z, -y)", from_y_up, Some(b)),
        (Some(a), _) => ("coordinates unchanged", id, Some(a)),
        _ => ("unknown (vertex count differs from the input)", id, None),
    };
    let pos: Vec<Point3> = g.pos.iter().map(|p| map(*p)).collect();
    let nrm_err = match (&g.nrm, pos_err) {
        (Some(n), Some(_)) => Some(
            n.iter()
                .zip(ref_n)
                .map(|(a, r)| angle_deg(map(*a).map(|x| x as f64), *r))
                .fold(0f64, f64::max),
        ),
        _ => None,
    };
    let gm = Mesh::from_triangles(&pos, &g.idx).map_err(|e| e.to_string())?;
    let q = compare(
        inp_mesh,
        &gm,
        &QualityOptions {
            samples,
            ..Default::default()
        },
    );
    // Round trip through meshforge's importer.
    let rt = match meshforge::io::gltf::import(bytes) {
        Ok(s) => json!({
            "ok": true,
            "objects": s.objects.len(),
            "verts": s.objects.iter().map(|o| o.mesh.num_vertices()).sum::<usize>(),
            "faces": s.objects.iter().map(|o| o.mesh.num_faces()).sum::<usize>(),
        }),
        Err(e) => json!({ "ok": false, "error": e.to_string() }),
    };
    let tris: Vec<[u32; 3]> = g.idx.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
    let json = json!({
        "bytes": g.bytes,
        "vertices": g.pos.len(),
        "triangles": tris.len(),
        "has_normals": g.nrm.is_some(),
        "axis": axis,
        "max_position_error": pos_err,
        "max_normal_error_deg": nrm_err.map(r),
        "vs_input": qrep(&q),
        "meshforge_import": rt,
    });
    let counts = (g.pos.len(), tris.len());
    Ok(GlbCheck {
        json,
        q,
        pos_err,
        nrm_err,
        tris,
        axis,
        counts,
    })
}

/// A triangle with its smallest index first (winding kept).
fn canon(t: [u32; 3]) -> [u32; 3] {
    let k = (0..3).min_by_key(|&i| t[i]).unwrap_or(0);
    [t[k], t[(k + 1) % 3], t[(k + 2) % 3]]
}

fn gltf_case(
    name: &str,
    bdir: &Path,
    mdir: &Path,
    inp: &MeshFile,
    samples: usize,
    t: &Tol,
) -> Result<(Value, String, String, Vec<String>), String> {
    let rd = |p: PathBuf| std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()));
    let (bb, mb) = (
        rd(bdir.join(format!("{name}.glb")))?,
        rd(mdir.join(format!("{name}.glb")))?,
    );
    let inp_mesh = mesh(inp)?;
    let (acc, _) = reference_normals(inp);
    let cb = check_glb(&bb, inp, &inp_mesh, &acc, samples)?;
    let cm = check_glb(&mb, inp, &inp_mesh, &acc, samples)?;
    // Triangles of the two files against each other (vertex numbering is the
    // input's when both kept it).
    let same_tris = (cb.pos_err.is_some() && cm.pos_err.is_some()).then(|| {
        let set: std::collections::HashSet<[u32; 3]> = cb.tris.iter().map(|&x| canon(x)).collect();
        cm.tris.iter().filter(|&&x| set.contains(&canon(x))).count()
    });
    let metrics = json!({
        "blender": cb.json,
        "meshforge": cm.json,
        "triangles_in_both_files": same_tris,
        "size_ratio_ours_over_blender": r(mb.len() as f64 / bb.len() as f64),
    });
    let ok = |c: &GlbCheck| {
        c.q.hausdorff as f64 * 100.0 <= t.match_h
            && c.q.flipped_faces == 0
            && c.nrm_err.is_some_and(|e| e <= t.match_n)
            && c.json["meshforge_import"]["ok"] == json!(true)
    };
    let mut notes = Vec::new();
    if cb.axis != cm.axis {
        notes.push(format!(
            "axis convention differs: ours {}, Blender {} (each relative to its own frame; compared after undoing it)",
            cm.axis, cb.axis
        ));
    }
    if let Some(n) = same_tris {
        if n != cm.tris.len() {
            notes.push(format!(
                "{} of {} triangles differ in diagonal or winding between the files",
                cm.tris.len() - n,
                cm.tris.len()
            ));
        }
    }
    let v = if ok(&cb) && ok(&cm) && cb.counts == cm.counts {
        "match"
    } else if ok(&cm) {
        notes.push("ours round-trips exactly; files differ in layout".into());
        "within tolerance"
    } else {
        "differs"
    };
    let summary = format!(
        "round trip vs input: pos err {} / {}, normal err {} / {}, H {}% / {}% (ours / Blender) · V {} / {}, tris {} / {} · size {:.1} / {:.1} MB",
        cm.pos_err.map_or("–".into(), |e| format!("{e:.1e}")),
        cb.pos_err.map_or("–".into(), |e| format!("{e:.1e}")),
        cm.nrm_err.map_or("–".into(), |e| format!("{e:.1e}°")),
        cb.nrm_err.map_or("–".into(), |e| format!("{e:.1e}°")),
        fmt_pct(cm.q.hausdorff as f64 * 100.0),
        fmt_pct(cb.q.hausdorff as f64 * 100.0),
        cm.counts.0, cb.counts.0, cm.counts.1, cb.counts.1,
        mb.len() as f64 / 1e6, bb.len() as f64 / 1e6,
    );
    Ok((metrics, summary, v.into(), notes))
}

// ---------------------------------------------------------------------------
// gltf_roundtrip: materials, texture maps and image bytes kept
// ---------------------------------------------------------------------------

/// What one round-tripped file kept of the input's materials and images.
struct RtCheck {
    json: Value,
    /// Material factors and flags equal to the input's (within 1e-4).
    params_equal: usize,
    /// Texture maps present with the same UV set, transform and wrap.
    maps_kept: usize,
    /// Maps whose image bytes are identical to the input's.
    bytes_identical: usize,
    hausdorff_pct: f64,
    tris: usize,
}

fn rt_check(inp: &[u8], out: &[u8], opts: &QualityOptions) -> Result<RtCheck, String> {
    use meshforge::io::gltf::{self, Material, TextureRef};
    let si = gltf::read_material_set(inp, None).map_err(|e| e.to_string())?;
    let so = gltf::read_material_set(out, None).map_err(|e| e.to_string())?;
    let close = |a: f32, b: f32| (a - b).abs() <= 1e-4;
    let (mut params_equal, mut maps_kept, mut bytes_identical, mut maps_total) = (0, 0, 0, 0);
    let mut missing_materials = Vec::new();
    let mut lost = Vec::new();
    for mi in &si.materials {
        let Some(mo) = so.materials.iter().find(|m| m.name == mi.name) else {
            missing_materials.push(mi.name.clone());
            continue;
        };
        let eff = |m: &Material| m.emissive.map(|x| x * m.emissive_strength);
        let alpha = |m: &Material| {
            m.alpha_mode.unwrap_or(if m.base_color[3] < 1.0 {
                gltf::AlphaMode::Blend
            } else {
                gltf::AlphaMode::Opaque
            })
        };
        let p_ok = (0..4).all(|k| close(mi.base_color[k], mo.base_color[k]))
            && close(mi.metallic, mo.metallic)
            && close(mi.roughness, mo.roughness)
            && (0..3).all(|k| close(eff(mi)[k], eff(mo)[k]))
            && alpha(mi) == alpha(mo)
            && (alpha(mi) != gltf::AlphaMode::Mask || close(mi.alpha_cutoff, mo.alpha_cutoff))
            && mi.double_sided == mo.double_sided;
        if p_ok {
            params_equal += 1;
        } else {
            lost.push(format!("{}: factors/flags", mi.name));
        }
        let names = [
            "base_color",
            "metallic_roughness",
            "normal",
            "occlusion",
            "emissive",
            "anisotropy",
        ];
        for (k, (ti, to)) in mi.textures().iter().zip(mo.textures()).enumerate() {
            let Some(ti) = ti else { continue };
            maps_total += 1;
            let Some(to) = to else {
                lost.push(format!("{}: {} map", mi.name, names[k]));
                continue;
            };
            let tr = |t: &TextureRef| t.transform.unwrap_or_default();
            let (a, b) = (tr(ti), tr(to));
            let same = ti.tex_coord == to.tex_coord
                && close(ti.scale, to.scale)
                && (0..2).all(|j| close(a.offset[j], b.offset[j]) && close(a.scale[j], b.scale[j]))
                && close(a.rotation, b.rotation)
                && ti.sampler.wrap_s == to.sampler.wrap_s
                && ti.sampler.wrap_t == to.sampler.wrap_t;
            if same {
                maps_kept += 1;
            } else {
                lost.push(format!("{}: {} map settings", mi.name, names[k]));
            }
            let bytes = |set: &gltf::MaterialSet, t: &TextureRef| {
                set.images.get(t.image).and_then(|i| i.data.clone())
            };
            if bytes(&si, ti).is_some() && bytes(&si, ti) == bytes(&so, to) {
                bytes_identical += 1;
            }
        }
    }
    let gi = gltf::import(inp).map_err(|e| e.to_string())?;
    let go = gltf::import(out).map_err(|e| e.to_string())?;
    let (Some(a), Some(b)) = (gi.objects.first(), go.objects.first()) else {
        return Err("a file has no mesh".into());
    };
    let q = compare(&a.mesh, &b.mesh, opts);
    let tris: usize = go.objects.iter().map(|o| o.mesh.to_triangles().len()).sum();
    let has_color = b
        .mesh
        .attr(meshforge::AttrDomain::Corner, meshforge::attr::COLOR0)
        .is_some()
        || b.mesh
            .attr(meshforge::AttrDomain::Vertex, meshforge::attr::COLOR0)
            .is_some();
    Ok(RtCheck {
        json: json!({
            "materials": so.materials.len(), "images": so.images.len(),
            "missing_materials": missing_materials,
            "params_equal": params_equal, "maps_total": maps_total, "maps_kept": maps_kept,
            "image_bytes_identical": bytes_identical, "lost": lost,
            "vertex_colors": has_color, "hausdorff_pct": r(q.hausdorff as f64 * 100.0),
            "triangles": tris, "bytes": out.len(),
        }),
        params_equal,
        maps_kept,
        bytes_identical,
        hausdorff_pct: q.hausdorff as f64 * 100.0,
        tris,
    })
}

fn roundtrip_case(
    dir: &Path,
    name: &str,
    bdir: &Path,
    mdir: &Path,
    samples: usize,
) -> Result<(Value, String, String, Vec<String>), String> {
    let rd = |p: PathBuf| std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()));
    let inp = rd(mdir.join(format!("{name}.input.glb")))?;
    let (bb, mb) = (
        rd(bdir.join(format!("{name}.glb")))?,
        rd(mdir.join(format!("{name}.glb")))?,
    );
    let opts = QualityOptions {
        samples,
        ..Default::default()
    };
    let cb = rt_check(&inp, &bb, &opts)?;
    let cm = rt_check(&inp, &mb, &opts)?;
    let gi = meshforge::io::gltf::read_material_set(&inp, None).map_err(|e| e.to_string())?;
    let n_mat = gi.materials.len();
    let n_maps: usize = gi
        .materials
        .iter()
        .map(|m| m.textures().iter().filter(|t| t.is_some()).count())
        .sum();
    let metrics = json!({ "input": { "materials": n_mat, "maps": n_maps, "bytes": inp.len() },
                          "blender": cb.json, "meshforge": cm.json });
    let (same, note) = same_input_note(dir, name);
    let mut notes = vec![note];
    let full = |c: &RtCheck| c.params_equal == n_mat && c.maps_kept == n_maps;
    let no_worse = cm.params_equal >= cb.params_equal
        && cm.maps_kept >= cb.maps_kept
        && cm.bytes_identical >= cb.bytes_identical
        && cm.hausdorff_pct <= cb.hausdorff_pct.max(1e-4);
    let v = if !same {
        "differs"
    } else if full(&cm) && full(&cb) && cm.bytes_identical == cb.bytes_identical && no_worse {
        "match"
    } else if no_worse && full(&cm) {
        if cb.bytes_identical < n_maps {
            notes.push(format!(
                "Blender re-encodes texture images: {} of {} maps keep their bytes (ours {})",
                cb.bytes_identical, n_maps, cm.bytes_identical
            ));
        }
        "within tolerance"
    } else {
        notes.push("meshforge keeps less of the materials than Blender".into());
        "differs"
    };
    let summary = format!(
        "vs input: materials equal {}/{} / {}/{}, maps kept {}/{} / {}/{}, image bytes identical {}/{} / {}/{} (ours / Blender) · H {}% / {}% · tris {} / {} · size {:.1} / {:.1} MB",
        cm.params_equal, n_mat, cb.params_equal, n_mat,
        cm.maps_kept, n_maps, cb.maps_kept, n_maps,
        cm.bytes_identical, n_maps, cb.bytes_identical, n_maps,
        fmt_pct(cm.hausdorff_pct), fmt_pct(cb.hausdorff_pct), cm.tris, cb.tris,
        mb.len() as f64 / 1e6, bb.len() as f64 / 1e6,
    );
    Ok((metrics, summary, v.into(), notes))
}

/// `anim_export`: each side's GLB read back by meshforge's importer and
/// posed at several times (every action sampled), against the input file
/// posed the same way: the largest distance between the posed vertex sets
/// (each point to its nearest in the other, both ways).
fn anim_export_case(
    dir: &Path,
    name: &str,
    bdir: &Path,
    mdir: &Path,
) -> Result<(Value, String, String, Vec<String>), String> {
    use meshforge_bench::anim_quality::{glb_anim_summary, live_positions, max_nearest, posed_at};
    let rd = |p: PathBuf| std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()));
    let inp = rd(mdir.join(format!("{name}.input.glb")))?;
    let (bb, mb) = (
        rd(bdir.join(format!("{name}.glb")))?,
        rd(mdir.join(format!("{name}.glb")))?,
    );
    let times = [0.0f32, 0.3, 0.75, 1.0, 1.6, 2.0];
    let mut worst = [0.0f64; 2];
    let mut per_time = Vec::new();
    let mut diag = 0.0f64;
    for &t in &times {
        let pi = live_positions(&posed_at(&inp, t)?);
        let mut lo = [f64::MAX; 3];
        let mut hi = [f64::MIN; 3];
        for p in &pi {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k] as f64);
                hi[k] = hi[k].max(p[k] as f64);
            }
        }
        diag = diag.max((0..3).map(|k| (hi[k] - lo[k]).powi(2)).sum::<f64>().sqrt());
        let mut row = json!({ "time": t });
        for (i, (side, bytes)) in [("blender", &bb), ("meshforge", &mb)].into_iter().enumerate() {
            let e = match posed_at(bytes, t) {
                Ok(m) => {
                    let ps = live_positions(&m);
                    max_nearest(&ps, &pi).max(max_nearest(&pi, &ps))
                }
                Err(_) => f64::INFINITY,
            };
            worst[i] = worst[i].max(e);
            row[side] = json!(if e.is_finite() { json!(e) } else { json!("unreadable") });
        }
        per_time.push(row);
    }
    let (sb, sm) = (glb_anim_summary(&bb), glb_anim_summary(&mb));
    let metrics = json!({
        "input": { "bytes": inp.len(), "glb": glb_anim_summary(&inp), "bbox_diagonal": diag },
        "blender": { "bytes": bb.len(), "glb": sb, "max_error": worst[0] },
        "meshforge": { "bytes": mb.len(), "glb": sm, "max_error": worst[1] },
        "per_time": per_time,
    });
    let (same, note) = same_input_note(dir, name);
    let mut notes = vec![note];
    let tol = 1e-4 * diag.max(1e-9);
    let v = if !same {
        "differs"
    } else if worst[1] <= tol && worst[0] <= tol {
        "match"
    } else if worst[1] <= worst[0].max(tol) {
        notes.push(format!(
            "Blender's file is {:.2e} from the input at worst (ours {:.2e})",
            worst[0], worst[1]
        ));
        "within tolerance"
    } else {
        notes.push("meshforge's round trip moves the posed mesh more than Blender's".into());
        "differs"
    };
    let summary = format!(
        "posed round-trip error max {:.2e} / {:.2e} (ours / Blender; diag {:.2}) · targets {} / {} · channels {} / {} · size {:.2} / {:.2} MB",
        worst[1], worst[0], diag,
        sm["morph_targets"], sb["morph_targets"], sm["channels"], sb["channels"],
        mb.len() as f64 / 1e6, bb.len() as f64 / 1e6,
    );
    Ok((metrics, summary, v.into(), notes))
}

// ---------------------------------------------------------------------------
// Driver
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Shading and normals (bench-blender/normals_bench.py)
// ---------------------------------------------------------------------------

/// mean, p95, max of a list of angles.
fn stats95(mut v: Vec<f64>) -> Value {
    if v.is_empty() {
        return json!(null);
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let mean = v.iter().sum::<f64>() / v.len() as f64;
    let p95 = v[(v.len() * 95 / 100).min(v.len() - 1)];
    json!({ "mean_deg": r(mean), "p95_deg": r(p95), "max_deg": r(v[v.len() - 1]), "n": v.len() })
}

/// Per-corner normal angle, ours vs Blender's, on the same polygons: the
/// corner of each face at the same vertex (both files number the input's
/// vertices the same way).
fn corner_normals_case(
    case: &Value,
    b: &MeshFile,
    m: &MeshFile,
) -> Result<(Value, String, String, Vec<String>), String> {
    if b.sizes != m.sizes || b.pos.len() != m.pos.len() {
        return Err("corner normals: the two meshes have different faces or vertex counts".into());
    }
    let nb = b
        .corner_normals
        .as_ref()
        .ok_or("Blender file has no corner normals")?;
    let nm = m
        .corner_normals
        .as_ref()
        .ok_or("meshforge file has no corner normals")?;
    let f64v = |n: &[f32; 3]| n.map(|x| x as f64);
    let (ob, om) = (b.offsets(), m.offsets());
    let mut e = Vec::with_capacity(nb.len());
    let mut unmatched = 0usize;
    for f in 0..b.sizes.len() {
        let (b0, b1) = (ob[f] as usize, ob[f + 1] as usize);
        let (m0, m1) = (om[f] as usize, om[f + 1] as usize);
        for (&v, n) in b.corners[b0..b1].iter().zip(&nb[b0..b1]) {
            match (m0..m1).find(|&j| m.corners[j] == v) {
                Some(j) => e.push(angle_deg(f64v(n), f64v(&nm[j]))),
                None => unmatched += 1,
            }
        }
    }
    if unmatched > 0 {
        return Err(format!(
            "corner normals: {unmatched} corners have no counterpart"
        ));
    }
    let st = stats95(e);
    let q = case.get("quality").cloned().unwrap_or(json!({}));
    let g = |k: &str, d: f64| q.get(k).and_then(Value::as_f64).unwrap_or(d);
    let (mm, mp) = (
        g("match_corner_mean_deg", 0.01),
        g("match_corner_p95_deg", 0.05),
    );
    let (tm, tp) = (g("tol_corner_mean_deg", 0.5), g("tol_corner_p95_deg", 2.0));
    let v = |k: &str| st[k].as_f64().unwrap_or(f64::NAN);
    let summary = format!(
        "per-corner normal angle ours vs Blender: mean {:.2e}° p95 {:.2e}° max {:.2e}° over {} corners",
        v("mean_deg"),
        v("p95_deg"),
        v("max_deg"),
        st["n"]
    );
    let mut notes = Vec::new();
    let verdict = if v("mean_deg") <= mm && v("p95_deg") <= mp {
        "match"
    } else if v("mean_deg") <= tm && v("p95_deg") <= tp {
        notes.push(format!("within mean {tm}° / p95 {tp}°"));
        "within tolerance"
    } else {
        "differs"
    };
    Ok((
        json!({ "corner_normal_angle": st, "same_faces": true }),
        summary,
        verdict.into(),
        notes,
    ))
}

/// The file with vertices at exactly the same position merged (so a mesh
/// cut along inconsistently wound edges is measured as one surface).
fn welded(f: &MeshFile) -> MeshFile {
    let mut map = std::collections::HashMap::new();
    let mut id = Vec::with_capacity(f.pos.len());
    for p in &f.pos {
        let k = p.map(|x| (x + 0.0).to_bits());
        let n = map.len() as u32;
        id.push(*map.entry(k).or_insert(n));
    }
    MeshFile {
        pos: f.pos.clone(),
        sizes: f.sizes.clone(),
        corners: f.corners.iter().map(|&c| id[c as usize]).collect(),
        ..Default::default()
    }
}

fn newell(f: &MeshFile, face: &[u32]) -> [f64; 3] {
    let mut n = [0.0f64; 3];
    for k in 0..face.len() {
        let a = f.pos[face[k] as usize].map(|x| x as f64);
        let b = f.pos[face[(k + 1) % face.len()] as usize].map(|x| x as f64);
        n[0] += (a[1] - b[1]) * (a[2] + b[2]);
        n[1] += (a[2] - b[2]) * (a[0] + b[0]);
        n[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    n
}

/// Winding rows: faces whose orientation differs from Blender's (same face
/// order on both sides), inconsistently wound edges on each side (welded by
/// position), and the signed volume of each.
fn winding_case(
    b: &MeshFile,
    m: &MeshFile,
) -> Result<(Value, String, String, Vec<String>), String> {
    if b.sizes != m.sizes {
        return Err("winding: the two meshes have different faces".into());
    }
    let differ = b
        .faces()
        .zip(m.faces())
        .filter(|(fb, fm)| dot(newell(b, fb), newell(m, fm)) < 0.0)
        .count();
    let (tb, tm) = (Topology::of(&welded(b)), Topology::of(&welded(m)));
    let (vb, vm) = (signed_volume(&b.pos, b), signed_volume(&m.pos, m));
    let summary = format!(
        "faces wound unlike Blender: {differ} of {}; inconsistent edges ours {} / Blender {}; volume ours {:.6} / Blender {:.6}",
        b.sizes.len(),
        tm.misoriented_edges,
        tb.misoriented_edges,
        vm,
        vb
    );
    let mut notes = Vec::new();
    let verdict = if differ == 0 && tm.misoriented_edges <= tb.misoriented_edges {
        "match"
    } else if tm.misoriented_edges <= tb.misoriented_edges && differ * 100 <= b.sizes.len() {
        notes.push(
            "at most 1% of the faces wound unlike Blender's, no more inconsistent edges".into(),
        );
        "within tolerance"
    } else {
        "differs"
    };
    Ok((
        json!({
            "faces": b.sizes.len(),
            "faces_wound_unlike_blender": differ,
            "inconsistent_edges": { "meshforge": tm.misoriented_edges, "blender": tb.misoriented_edges },
            "volume": { "meshforge": r(vm), "blender": r(vb) },
        }),
        summary,
        verdict.into(),
        notes,
    ))
}

/// `<name>.weights.bin` (crates/meshforge-bench/src/rig_weights.rs `dump`,
/// bench-blender/rig_weights_bench.py): per vertex (joint, weight) pairs.
fn read_weights(path: &Path) -> Result<Vec<Vec<(u16, f32)>>, String> {
    let b = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if b.len() < 8 || &b[..4] != b"MFWW" {
        return Err(format!("{}: not a weights file", path.display()));
    }
    let n = u32::from_le_bytes(b[4..8].try_into().unwrap()) as usize;
    let mut at = 8;
    let mut rows = Vec::with_capacity(n);
    for _ in 0..n {
        let k = *b.get(at).ok_or("weights file truncated")? as usize;
        at += 1;
        let mut r = Vec::with_capacity(k);
        for _ in 0..k {
            let s = b.get(at..at + 6).ok_or("weights file truncated")?;
            r.push((
                u16::from_le_bytes([s[0], s[1]]),
                f32::from_le_bytes([s[2], s[3], s[4], s[5]]),
            ));
            at += 6;
        }
        rows.push(r);
    }
    Ok(rows)
}

/// Weight-editing rows: ours vs Blender on the same input weights. Normalize,
/// limit and clean are deterministic rules both sides document, so they
/// should match (1e-5); smooth uses different formulas, so its difference
/// is reported, not judged (both sides' sums and counts are).
fn weights_case(
    op: &str,
    name: &str,
    bdir: &Path,
    mdir: &Path,
) -> Result<(Value, String, String, Vec<String>), String> {
    let b = read_weights(&bdir.join(format!("{name}.weights.bin")))?;
    let m = read_weights(&mdir.join(format!("{name}.weights.bin")))?;
    if b.len() != m.len() {
        return Err(format!(
            "weights: {} vertices (Blender) vs {} (ours)",
            b.len(),
            m.len()
        ));
    }
    let (mut max_d, mut sum_d, mut pairs, mut set_differs) = (0f64, 0f64, 0usize, 0usize);
    let mut worst = 0usize;
    for (v, (rb, rm)) in b.iter().zip(&m).enumerate() {
        let mut joints: Vec<u16> = rb.iter().chain(rm).map(|x| x.0).collect();
        joints.sort_unstable();
        joints.dedup();
        let get = |r: &[(u16, f32)], j: u16| {
            r.iter()
                .filter(|x| x.0 == j)
                .map(|x| x.1 as f64)
                .sum::<f64>()
        };
        for &j in &joints {
            let d = (get(rb, j) - get(rm, j)).abs();
            if d > max_d {
                max_d = d;
                worst = v;
            }
            sum_d += d;
            pairs += 1;
        }
        let set = |r: &[(u16, f32)]| {
            let mut s: Vec<u16> = r.iter().filter(|x| x.1 > 0.0).map(|x| x.0).collect();
            s.sort_unstable();
            s
        };
        if set(rb) != set(rm) {
            set_differs += 1;
        }
    }
    let side = |rows: &[Vec<(u16, f32)>]| {
        let mut off = 0usize;
        let mut max_off = 0f64;
        let (mut max_inf, mut total, mut over4, mut unweighted) = (0usize, 0usize, 0usize, 0usize);
        for r in rows {
            let k = r.iter().filter(|x| x.1 > 0.0).count();
            let s: f64 = r.iter().map(|x| x.1 as f64).sum();
            if k == 0 {
                unweighted += 1;
            } else if (s - 1.0).abs() > 1e-4 {
                off += 1;
                max_off = max_off.max((s - 1.0).abs());
            }
            max_inf = max_inf.max(k);
            total += k;
            over4 += usize::from(k > 4);
        }
        json!({ "sum_off_1": off, "max_sum_error": r(max_off), "max_influences": max_inf,
                "influences": total, "over_4": over4, "unweighted": unweighted })
    };
    let (sb, sm) = (side(&b), side(&m));
    let mean_d = if pairs > 0 { sum_d / pairs as f64 } else { 0.0 };
    let summary = format!(
        "max |w ours - w Blender| {max_d:.2e} (vertex {worst}), mean {mean_d:.2e}; joint sets differ on {set_differs} of {} vertices; sums off 1: ours {} / Blender {}; max influences ours {} / Blender {}",
        b.len(),
        sm["sum_off_1"],
        sb["sum_off_1"],
        sm["max_influences"],
        sb["max_influences"]
    );
    let mut notes = Vec::new();
    let no_worse = sm["sum_off_1"].as_u64() <= sb["sum_off_1"].as_u64()
        && sm["max_influences"].as_u64() <= sb["max_influences"].as_u64();
    let verdict = if op == "weights_smooth" {
        notes.push("smoothing formulas differ (ours: (1 - factor) own + factor neighbour mean, every pass); the difference is reported, not judged".into());
        if no_worse {
            "reported"
        } else {
            "differs"
        }
    } else if max_d <= 1e-5 && set_differs == 0 {
        "match"
    } else if max_d <= 1e-3 && no_worse {
        notes.push(
            "largest weight difference at most 1e-3, sums and influence counts no worse".into(),
        );
        "within tolerance"
    } else {
        "differs"
    };
    Ok((
        json!({
            "vertices": b.len(),
            "max_abs_diff": max_d,
            "mean_abs_diff": mean_d,
            "worst_vertex": worst,
            "joint_set_differs": set_differs,
            "meshforge": sm,
            "blender": sb,
        }),
        summary,
        verdict.into(),
        notes,
    ))
}

fn checked_for(op: &str) -> &'static str {
    match op {
        "uv_unwrap_pack" | "uv_project_pack" | "uv_seams_unwrap" => {
            "UV stretch (L2, max), flips, overlap, packing, charts"
        }
        "uv_pin_reunwrap" => "pinned UVs unchanged, UV stretch (L2, max), flips, overlap",
        "uv_udim_pack" => "tiles = input, faces spanning tiles (0), stretch and flips vs the input, efficiency (reported)",
        "uv_texel_equalise" => "texel-density CV vs Blender, stretch, flips vs the input",
        "uv_align_rotation" => "axis alignment of UV edges vs Blender, stretch, flips vs the input",
        "uv_lightmap_pack" => "overlap (0), packing, smallest chart gap in texels, stretch, flips",
        "uv_relax" => "UV stretch (L2, max) after vs Blender, flips vs the input, overlap",
        "vertex_normals" => "per-vertex angle vs f64 reference and vs Blender",
        "shade" | "shade_auto_smooth" | "mark_sharp" | "weighted_normals" | "transfer_normals"
        | "set_normals" => "per-corner normal angle ours vs Blender (mean, p95, max)",
        "recalculate_normals" | "flip_normals" => {
            "faces wound unlike Blender, inconsistently wound edges (welded by position), signed volume"
        }
        "gltf_export" => {
            "both .glb read back: positions, normals, triangles vs input; meshforge import; size"
        }
        "voxel_remesh" | "decimate_modifier" => {
            "each result vs input (Hausdorff, mean, normals); closed/manifold; quads, valence 4, corner angles, aspect"
        }
        "skin" => "closed/manifold; quads, valence 4, corner angles, aspect",
        "decimate" => "each result vs input (Hausdorff, normals); ours vs Blender",
        "bake_curvature" => "Pearson correlation of each side's map with the torus's analytic mean curvature inside the UV coverage",
        "bake_thickness" => "Pearson correlation of ours with Blender's AO-inside map (different measures; reported)",
        "bake_normal" => "angle between ours and Blender's normals inside the UV coverage (mean, p95, max); object space: both vs the analytic terrain normal",
        "bake_lightmap" => "PSNR/SSIM of channel 0 inside the UV coverage: ours vs Blender, and both vs a converged 16384-path reference",
        "bake_ao" => "PSNR/SSIM inside the UV coverage (margin excluded): ours vs Blender, and both vs a converged high-sample reference",
        "boolean" => "Hausdorff, normals, closed/manifold, volume",
        "cloth" => "each side: stable, pins, penetrations, self-intersections, edge strain (+ Cusick DC/nodes); shapes compared",
        "revolve" | "loft" | "sweep_pipe" | "helix_tube" | "text" | "array" | "stl_import" => {
            "ours vs Blender, and each vs a reference surface: Hausdorff, normals, closed/manifold, volume"
        }
        "stl_export" => {
            "both .stl read back: triangles, positions, winding and facet normals vs input; welded closedness; size"
        }
        "scatter" => "copies (or faces) of both, closest pair against the asked minimum distance",
        "hierarchy_move" => "object counts of both, and where the last object ended up",
        "gltf_tree_export" => "node, mesh and root counts of both",
        "hair_generate" => {
            "strands of both: root distance to the surface, root-density evenness (CV), spacing, length vs target"
        }
        "hair_groom" => {
            "groomed strands of both vs their own input: roots kept, lengths (trim target / preserved), curvature before and after, tip clumping (tip vs root spacing)"
        }
        "hair_cards" => {
            "silhouette IoU and coverage of each result vs the strands (4 ortho views), triangles"
        }
        "hair_fur" => {
            "our alpha-tested shells + fins vs Blender's generated strands of the same length: silhouette IoU and coverage (4 ortho views)"
        }
        "hair_cards_bake" => {
            "the finest card level textured with each side's baked alpha: silhouette IoU and coverage vs the strands (4 ortho views) at alpha cutoffs 1/255, 0.3 (the hair_cards material's cutoff) and 0.5, beside opaque and flat-grey cards (controls); coverage accuracy (alpha-blended opacity vs the strands' fractional coverage per pixel: mean absolute error, bias) reported, not judged"
        }
        "hair_interpolate" => {
            "children of both: root distance to the surface, density evenness, child-to-guide deviation (own guides), lengths"
        }
        "anim_import" => {
            "both sides' imports posed at op_params.pose_time (every action sampled; Blender's evaluated mesh, converted to Y-up): ours vs Blender, Hausdorff and vertex delta"
        }
        "anim_export" => {
            "both .glb read back by meshforge's importer and posed (every action sampled) at 6 times vs the input file posed the same way: largest distance to the nearest input vertex, both ways; morph targets, channels, size"
        }
        "shape_key_blend" => "the blended positions: ours vs Blender (same vertex order), largest vertex difference",
        "weights_normalize" | "weights_limit" | "weights_clean" | "weights_smooth"
        | "weights_adjust" => {
            "skin weights ours vs Blender per (vertex, joint) (max and mean abs difference, a missing weight is 0); per side: vertices whose weights do not sum to 1 (1e-4), influences per vertex (max, total), vertices with a different joint set"
        }
        "gltf_roundtrip" => {
            "both .glb read back vs the input file: material factors, texture maps (UV set, transform, wrap), image bytes, geometry (Hausdorff), same input sha256"
        }
        _ => "Hausdorff, normals, closed/boundary, volume (closed)",
    }
}

/// Where a bake reference `<rc>.f32` of one side is read from: this run's
/// meshes (`"run"`), else the cached references in `<refs>/<side>/`
/// (`"env"`, `$MESHFORGE_BENCH_REFS`; converged references are "reference"
/// cases, built once with `--case`, never in a sweep). Missing: the run path.
fn ref_file_in(side_dir: &Path, side: &str, rc: &str, refs: Option<&Path>) -> (PathBuf, &'static str) {
    let here = side_dir.join(format!("{rc}.f32"));
    if here.exists() {
        return (here, "run");
    }
    match refs {
        Some(d) => (d.join(side).join(format!("{rc}.f32")), "env"),
        None => (here, "run"),
    }
}

fn ref_file(side_dir: &Path, side: &str, rc: &str) -> (PathBuf, &'static str) {
    let env = std::env::var_os("MESHFORGE_BENCH_REFS");
    ref_file_in(side_dir, side, rc, env.as_deref().map(Path::new))
}

/// Note for a reference that is in neither place: names the file, never falls back.
fn missing_ref_note(rc: &str, path: &Path, refs_set: bool) -> String {
    format!(
        "reference {rc} not found (looked at {}{}): not judged; rebuild: bench-blender/refs/README.md",
        path.display(),
        if refs_set { "" } else { "; MESHFORGE_BENCH_REFS not set" }
    )
}

/// `<side>/<file>` -> sha256 from bench-blender/refs/SHA256SUMS, or an
/// error naming the file when it cannot be read (then nothing is verified).
fn listed_ref_sums(root: &Path) -> Result<std::collections::HashMap<String, String>, String> {
    let p = root.join("bench-blender/refs/SHA256SUMS");
    let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(text
        .lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let sha = it.next()?.to_string();
            Some((it.next()?.to_string(), sha))
        })
        .collect())
}

/// sha256 of a reference file, where it came from, and whether it matches
/// the committed sum (`matches` is null when the file is not listed).
fn ref_check(path: &Path, source: &str, side: &str, rc: &str, sums: &std::collections::HashMap<String, String>) -> Value {
    let sha = std::fs::read(path).map(|b| meshforge_bench::sha256::hex(&b)).ok();
    let listed = sums.get(&format!("{side}/{rc}.f32")).cloned();
    let matches = match (&sha, &listed) {
        (Some(a), Some(b)) => json!(a == b),
        _ => Value::Null,
    };
    json!({ "path": path.display().to_string(), "source": source, "sha256": sha, "listed_sha256": listed, "matches": matches })
}

fn run(case: &Value, dir: &Path, root: &Path, samples: usize) -> Result<Value, String> {
    let name = case["name"].as_str().unwrap_or("?");
    let op = case["op"].as_str().unwrap_or("?");
    if op == "texture" {
        // Images, not meshes: bench-blender/tex_quality.py compares them
        // (bench_lib.sh runs it after this).
        return Ok(
            json!({ "name": name, "op": op, "status": "ok", "verdict": "tex_quality",
                          "summary": "image metrics in tex_quality.json (bench-blender/tex_quality.py)" }),
        );
    }
    let bdir = dir.join("meshes/blender");
    let mdir = dir.join("meshes/meshforge");
    let tol = Tol::of(case);
    if op == "hair_cards" {
        return hair_cards_case(case, &bdir, &mdir);
    }
    if op == "hair_cards_bake" {
        return hair_cards_bake_case(case, &bdir, &mdir);
    }
    if op == "hair_fur" {
        return hair_fur_case(case, &bdir, &mdir, root);
    }
    if op.starts_with("hair_") {
        let (metrics, summary, verdict, notes) = if op == "hair_groom" {
            groom_case(case, &bdir, &mdir)?
        } else {
            hair_case(case, &bdir, &mdir, root)?
        };
        return Ok(json!({
            "name": name, "op": op, "status": "ok",
            "checked": checked_for(op),
            "summary": summary,
            "verdict": verdict,
            "notes": notes,
            "metrics": metrics,
        }));
    }
    if op == "bake_ao" || op == "bake_lightmap" {
        return bake_case(case, &bdir, &mdir, root);
    }
    if op == "bake_normal" {
        return normal_case(case, &bdir, &mdir);
    }
    if op == "bake_curvature" || op == "bake_thickness" {
        return scalar_map_case(case, &bdir, &mdir);
    }
    if matches!(op, "scatter" | "hierarchy_move" | "gltf_tree_export") {
        return scene_case(case, dir);
    }
    let bpath = bdir.join(format!("{name}.mfbq"));
    let mpath = mdir.join(format!("{name}.mfbq"));
    for p in [&bpath, &mpath] {
        if !p.exists() {
            return Ok(json!({ "name": name, "op": op, "status": "missing",
                              "error": format!("{} not found", p.display()) }));
        }
    }
    let (b, m) = (load(&bpath)?, load(&mpath)?);
    let (metrics, summary, verdict, notes) = match op {
        "uv_unwrap_pack" | "uv_project_pack" => uv_case(&input(case, &mdir, root)?, &b, &m)?,
        "uv_seams_unwrap" => uv_case_kind(&input(case, &mdir, root)?, &b, &m, UvKind::Seams, None)?,
        "uv_udim_pack" => uv_case_kind(&input(case, &mdir, root)?, &b, &m, UvKind::Udim, None)?,
        "uv_texel_equalise" => {
            uv_case_kind(&input(case, &mdir, root)?, &b, &m, UvKind::Texel, None)?
        }
        "uv_align_rotation" => {
            uv_case_kind(&input(case, &mdir, root)?, &b, &m, UvKind::Align, None)?
        }
        "uv_lightmap_pack" => {
            uv_case_kind(&input(case, &mdir, root)?, &b, &m, UvKind::Lightmap, None)?
        }
        "uv_relax" => uv_case_kind(&input(case, &mdir, root)?, &b, &m, UvKind::Relax, None)?,
        "uv_pin_reunwrap" => {
            let path = mdir.join(format!("{name}.pins.json"));
            let pj: Value = serde_json::from_str(
                &std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?,
            )
            .map_err(|e| e.to_string())?;
            let pins: Vec<[usize; 2]> = serde_json::from_value(pj["corners"].clone())
                .map_err(|e| format!("{}: {e}", path.display()))?;
            uv_case_kind(
                &input(case, &mdir, root)?,
                &b,
                &m,
                UvKind::Pins,
                Some(&pins),
            )?
        }
        "vertex_normals" => normals_case(&b, &m, &tol)?,
        "shade" | "shade_auto_smooth" | "mark_sharp" | "weighted_normals" | "transfer_normals"
        | "set_normals" => corner_normals_case(case, &b, &m)?,
        "recalculate_normals" | "flip_normals" => winding_case(&b, &m)?,
        "gltf_export" => gltf_case(
            name,
            &bdir,
            &mdir,
            &input(case, &mdir, root)?,
            samples,
            &tol,
        )?,
        "voxel_remesh" | "decimate_modifier" => {
            let inp = input(case, &mdir, root)?;
            remesh_quality::remesh_case(
                Some(&inp),
                &b,
                &m,
                samples,
                &tol,
                &case["count_tolerance"],
            )?
        }
        "skin" => {
            remesh_quality::remesh_case(None, &b, &m, samples, &tol, &case["count_tolerance"])?
        }
        "decimate" => {
            let g = geometry(&b, &m, samples)?;
            let inp = mesh(&input(case, &mdir, root)?)?;
            let opts = QualityOptions {
                samples,
                ..Default::default()
            };
            let qb = compare(&inp, &mesh(&b)?, &opts);
            let qm = compare(&inp, &mesh(&m)?, &opts);
            let (hb, hm) = (qb.hausdorff as f64 * 100.0, qm.hausdorff as f64 * 100.0);
            let (mb_, mm_) = (qb.mean as f64 * 100.0, qm.mean as f64 * 100.0);
            let mut metrics = g.json.clone();
            metrics["vs_input"] = json!({ "blender": qrep(&qb), "meshforge": qrep(&qm) });
            let summary = format!(
                "vs input: H {}% / {}%, mean {}% / {}%, normal mean {:.2}° / {:.2}°, flipped {} / {} (ours / Blender) · ours vs Blender H {}% · {}",
                fmt_pct(hm), fmt_pct(hb), fmt_pct(mm_), fmt_pct(mb_),
                qm.normal_dev_mean_deg, qb.normal_dev_mean_deg, qm.flipped_faces, qb.flipped_faces,
                fmt_pct(g.q.hausdorff as f64 * 100.0), closed_str(&g)
            );
            let ratio = tol.vs_blender_ratio;
            let mut notes = vec![
                "different simplifiers: judged by error against the input, not by matching Blender"
                    .to_string(),
            ];
            let v = if hm <= hb * ratio
                && mm_ <= mb_ * ratio
                && qm.flipped_faces <= qb.flipped_faces
            {
                if hm <= hb && mm_ <= mb_ {
                    notes.push("Hausdorff and mean error vs input no worse than Blender".into());
                } else {
                    notes.push(format!("error vs input within {ratio}x of Blender's"));
                }
                "within tolerance"
            } else {
                notes.push(format!(
                    "error vs input: Hausdorff {:.2}x, mean {:.2}x Blender's (limit {ratio}x); flipped {} vs {}",
                    hm / hb.max(1e-12),
                    mm_ / mb_.max(1e-12),
                    qm.flipped_faces,
                    qb.flipped_faces
                ));
                "differs"
            };
            (metrics, summary, v.to_string(), notes)
        }
        "cloth" => cloth_quality::cloth_case(case, dir, &input(case, &mdir, root)?, &b, &m, samples)?,
        "gltf_roundtrip" => roundtrip_case(dir, name, &bdir, &mdir, samples)?,
        "anim_export" => anim_export_case(dir, name, &bdir, &mdir)?,
        "weights_normalize" | "weights_limit" | "weights_clean" | "weights_smooth"
        | "weights_adjust" => {
            weights_case(op, name, &bdir, &mdir)?
        }
        "stl_export" => stl_case(
            name,
            &bdir,
            &mdir,
            &input(case, &mdir, root)?,
            samples,
            &tol,
        )?,
        _ => {
            let g = geometry(&b, &m, samples)?;
            let (mut v, why) = geo_verdict(&g, &tol);
            let mut notes = why;
            let mut metrics = g.json.clone();
            let mut summary = geo_summary(&g);
            let rpath = mdir.join(format!("{name}.reference.mfbq"));
            if rpath.exists() {
                let rf = load(&rpath)?;
                let rr = vs_reference(&g, &b, &m, &rf, samples, &tol, case)?;
                metrics["vs_reference"] = rr.json;
                summary += &rr.summary;
                let own_ref = case["quality"]["self_reference"].as_bool() == Some(true);
                // With an own-build reference, a direct ours-vs-Blender
                // "within tolerance" (the case's tol_* thresholds) stands:
                // it does not rest on the reference.
                if v != "match" && !(own_ref && v == "within tolerance") {
                    if own_ref {
                        // The reference is our own construction: it cannot
                        // judge us against Blender (README "Reference surfaces").
                        v = "unjudged (own reference)".into();
                        notes = vec![format!(
                            "reference is meshforge's own build, so ours vs reference ({}) is not evidence; numbers reported, not judged",
                            rr.verdict
                        )];
                        notes.extend(rr.notes);
                    } else {
                        v = rr.verdict;
                        notes = rr.notes;
                    }
                }
            }
            if op == "stl_import" || op == "anim_import" {
                let (same, note) = same_input_note(dir, name);
                if !same {
                    v = "differs".into();
                }
                notes.push(note);
            }
            // Vertex-exact cases (quality.match_vertex_delta /
            // tol_vertex_delta): with the same vertex order and faces the
            // largest vertex difference is the measure; Hausdorff and
            // normals then also see how each side splits bent quads.
            if g.json["same_vertex_order_and_faces"] == json!(true) && v != "match" {
                let q = &case["quality"];
                if let Some(d) = g.json["max_vertex_delta"].as_f64() {
                    let (m, t) = (q["match_vertex_delta"].as_f64(), q["tol_vertex_delta"].as_f64());
                    if m.is_some_and(|m| d <= m) {
                        v = "match".into();
                        notes = vec![format!(
                            "vertex match: largest vertex difference {d:.1e} <= {:.0e} with the same vertex order and faces (Hausdorff and normals also see how each side splits bent quads)",
                            m.unwrap_or(0.0)
                        )];
                    } else if t.is_some_and(|t| d <= t) {
                        v = "within tolerance".into();
                        notes = vec![format!(
                            "largest vertex difference {d:.1e} <= {:.0e} with the same vertex order and faces",
                            t.unwrap_or(0.0)
                        )];
                    }
                }
            }
            if let Some(n) = case.get("quality").and_then(|q| q["note"].as_str()) {
                notes.push(n.to_string());
            }
            if g.json["same_vertex_order_and_faces"] == json!(true) {
                notes.insert(
                    0,
                    format!(
                        "identical faces and vertex order; max vertex difference {:.1e}; per-vertex distance max {} % / mean {} % of the diagonal",
                        g.json["max_vertex_delta"].as_f64().unwrap_or(f64::NAN),
                        g.json["vertex_dist_pct"]["max"],
                        g.json["vertex_dist_pct"]["mean"]
                    ),
                );
            }
            (metrics, summary, v, notes)
        }
    };
    Ok(json!({
        "name": name, "op": op, "status": "ok",
        "checked": checked_for(op),
        "summary": summary,
        "verdict": verdict,
        "notes": notes,
        "metrics": metrics,
    }))
}

// ---------------------------------------------------------------------------
// Hair cases: the same measures on both sides' strands (.mfhc).
// ---------------------------------------------------------------------------

/// Measures of one side's strands.
fn hair_side(
    c: &meshforge::strands::Curves,
    guides: Option<&meshforge::strands::Curves>,
    bvh: &meshforge::weights::bvh::Bvh,
    target_len: f64,
) -> Value {
    use meshforge::strands::metrics::{child_guide_deviation, density_stats, length_stats};
    let roots: Vec<Point3> = (0..c.len()).map(|i| c.strand(i)[0]).collect();
    let mut rerr: Vec<f64> = roots
        .iter()
        .map(|&p| bvh.closest_point_f64(p, f32::INFINITY).map_or(f64::INFINITY, |h| (h.dist2 as f64).sqrt()))
        .collect();
    rerr.sort_by(f64::total_cmp);
    let n = rerr.len().max(1);
    let d = density_stats(&roots, 8);
    let l = length_stats(c);
    let mut v = json!({
        "strands": c.len(),
        "points": c.num_points(),
        "points_per_strand": c.uniform_points(),
        "root_dist_max": r(*rerr.last().unwrap_or(&0.0)),
        "root_dist_mean": r(rerr.iter().sum::<f64>() / n as f64),
        "density_cv_k8": r(d.density_cv),
        "min_spacing": r(d.min_spacing),
        "mean_spacing": r(d.mean_spacing),
        "length_min": r(l.min), "length_mean": r(l.mean), "length_max": r(l.max),
    });
    if target_len > 0.0 {
        v["length_err_max"] = json!(r((l.max - target_len).abs().max((l.min - target_len).abs())));
    }
    // Painted density map half_y (weight 0.5 + 0.5 y): the share of roots
    // with y > 0 should be about 0.75 (the map's integral over the upper
    // half of a sphere).
    v["upper_share"] = json!(r(roots.iter().filter(|p| p[1] > 0.0).count() as f64 / n as f64));
    // Texture density map u_wave: the mean map value at the roots (roots
    // spread in proportion to the map give the integral of map^2 / map).
    // Roots in the UV seam strip (one segment of the 128-segment sphere on
    // each side of u = 0 / 1) are left out: there the triangles' corner UVs
    // jump from 1 to 0, so a root's UV is not the u of its position.
    let off_seam: Vec<f64> =
        roots.iter().map(u_of).filter(|u| (U_SEAM..1.0 - U_SEAM).contains(u)).map(u_wave).collect();
    v["u_wave_mean"] = json!(r(off_seam.iter().sum::<f64>() / off_seam.len().max(1) as f64));
    if let Some(g) = guides {
        let dev = child_guide_deviation(c, g);
        v["guides"] = json!(g.len());
        v["child_guide_dev_mean"] = json!(r(dev.mean));
        v["child_guide_dev_p95"] = json!(r(dev.p95));
    }
    v
}

/// The `u_wave` density texture of the hair cases (crates/meshforge-bench/src/hair.rs)
/// value at u (u = atan2(z, x) / 2 pi + 0.5 on the unit sphere): 8 texels,
/// bilinear, repeating.
fn u_of(p: &[f32; 3]) -> f64 {
    (p[2] as f64).atan2(p[0] as f64) / std::f64::consts::TAU + 0.5
}

/// Half-width of the left-out seam strip in u (1.5 segments of 128).
const U_SEAM: f64 = 1.5 / 128.0;

fn u_wave(u: f64) -> f64 {
    const T: [f64; 8] = [0.0, 0.25, 0.5, 1.0, 1.0, 0.5, 0.25, 0.0];
    let x = (u - u.floor()) * 8.0 - 0.5;
    let x0 = x.floor();
    let t = x - x0;
    let i = (x0 as i64).rem_euclid(8) as usize;
    T[i] * (1.0 - t) + T[(i + 1) % 8] * t
}

/// What the mean `u_wave` value at roots spread by the map should be:
/// integral of map^2 over integral of map (the sphere's area is uniform in u).
fn u_wave_expected_mean() -> f64 {
    let n = 100_000;
    let (mut a, mut b) = (0.0, 0.0);
    for k in 0..n {
        let u = (k as f64 + 0.5) / n as f64;
        if !(U_SEAM..1.0 - U_SEAM).contains(&u) {
            continue;
        }
        let w = u_wave(u);
        a += w * w;
        b += w;
    }
    a / b
}

fn hair_case(
    case: &Value,
    bdir: &Path,
    mdir: &Path,
    root: &Path,
) -> Result<(Value, String, String, Vec<String>), String> {
    use meshforge_bench::curvefile::CurveFile;
    let name = case["name"].as_str().unwrap_or("?");
    let op = case["op"].as_str().unwrap_or("?");
    let inp = input(case, mdir, root)?;
    let m = mesh(&inp)?;
    let tris: Vec<[u32; 3]> = m.to_triangles();
    let bvh = meshforge::weights::bvh::Bvh::new(m.positions(), &tris);
    let p = &case["op_params"];
    let interp = op == "hair_interpolate";
    // Generate: straight strands of exactly `length` (length_random 0).
    let target = if !interp && p["length_random"].as_f64().unwrap_or(0.0) == 0.0 {
        p["length"].as_f64().unwrap_or(0.0)
    } else {
        0.0
    };
    let side = |dir: &Path| -> Result<Value, String> {
        let c = CurveFile::read(&dir.join(format!("{name}.mfhc")))?.to_curves();
        let g = if interp {
            Some(CurveFile::read(&dir.join(format!("{name}.guides.mfhc")))?.to_curves())
        } else {
            None
        };
        Ok(hair_side(&c, g.as_ref(), &bvh, target))
    };
    let (b, mf) = (side(bdir)?, side(mdir)?);
    let num = |v: &Value, k: &str| v[k].as_f64().unwrap_or(f64::NAN);
    let mut notes = vec![
        "different random roots on each side: distributions are compared, not points".to_string(),
    ];
    let mut worse = Vec::new();
    // NaN (a missing measure) counts as worse.
    let le = |a: f64, b: f64| a <= b;
    // Roots on the surface: ours within 1e-5 or no worse than Blender's.
    let (rm, rb) = (num(&mf, "root_dist_max"), num(&b, "root_dist_max"));
    if !le(rm, rb.max(1e-5)) {
        worse.push(format!("root distance max {rm:.2e} vs Blender {rb:.2e}"));
    }
    // Density evenness: no worse than Blender's (5% slack for sampling).
    let (dm, db) = (num(&mf, "density_cv_k8"), num(&b, "density_cv_k8"));
    if !le(dm, db * 1.05) {
        worse.push(format!("density CV {dm:.3} vs Blender {db:.3}"));
    }
    if target > 0.0 {
        let (lm, lb) = (num(&mf, "length_err_max"), num(&b, "length_err_max"));
        if !le(lm, lb.max(1e-5)) {
            worse.push(format!("length error {lm:.2e} vs Blender {lb:.2e}"));
        }
    }
    if p["density_map"].as_str() == Some("half_y") {
        // Map fidelity: the share of roots on the upper half vs the map's 0.75.
        let (um, ub) = (num(&mf, "upper_share"), num(&b, "upper_share"));
        notes.push(format!("density map half_y: upper-half share {um:.4} (Blender {ub:.4}, map 0.75)"));
        if !le((um - 0.75).abs(), (ub - 0.75).abs() + 0.01) {
            worse.push(format!("density map followed less closely: {um:.4} vs Blender {ub:.4} (map 0.75)"));
        }
        // The mask makes density uneven on purpose: evenness is not judged.
        worse.retain(|w| !w.starts_with("density CV"));
    }
    if p["density_texture"].as_str() == Some("u_wave") {
        // Map fidelity: the mean map value at the roots vs what roots spread
        // in proportion to the map give.
        let want = u_wave_expected_mean();
        let (um, ub) = (num(&mf, "u_wave_mean"), num(&b, "u_wave_mean"));
        notes.push(format!("density texture u_wave: mean map value at roots {um:.4} (Blender {ub:.4}, map {want:.4})"));
        if !le((um - want).abs(), (ub - want).abs() + 0.01) {
            worse.push(format!("density texture followed less closely: {um:.4} vs Blender {ub:.4} (map {want:.4})"));
        }
        worse.retain(|w| !w.starts_with("density CV"));
    }
    if interp {
        let (gm, gb) = (num(&mf, "child_guide_dev_mean"), num(&b, "child_guide_dev_mean"));
        if !le(gm, gb * 1.1 + 1e-4) {
            worse.push(format!("child-guide deviation {gm:.4} vs Blender {gb:.4}"));
        }
        let (lm, lb) = (num(&mf, "length_max"), num(&b, "length_max"));
        notes.push(format!("longest child {lm:.4} (Blender {lb:.4}); guides {}", p["length"]));
    }
    let summary = format!(
        "roots max {:.1e} / {:.1e}, density CV {:.3} / {:.3}, min spacing {:.2e} / {:.2e}{} (ours / Blender)",
        rm,
        rb,
        dm,
        db,
        num(&mf, "min_spacing"),
        num(&b, "min_spacing"),
        if interp {
            format!(
                ", child-guide dev {:.4} / {:.4}",
                num(&mf, "child_guide_dev_mean"),
                num(&b, "child_guide_dev_mean")
            )
        } else {
            format!(", length err {:.1e} / {:.1e}", num(&mf, "length_err_max"), num(&b, "length_err_max"))
        }
    );
    let verdict = if worse.is_empty() {
        notes.push("no measure worse than Blender's".into());
        "within tolerance"
    } else {
        notes.extend(worse);
        "differs"
    };
    if let Some(n) = case.get("quality").and_then(|q| q["note"].as_str()) {
        notes.push(n.to_string());
    }
    Ok((json!({ "blender": b, "meshforge": mf }), summary, verdict.to_string(), notes))
}

/// Mean turning angle (degrees) at the interior points of all strands.
fn mean_turn_deg(c: &meshforge::strands::Curves) -> f64 {
    let (mut sum, mut n) = (0.0f64, 0usize);
    for i in 0..c.len() {
        for w in c.strand(i).windows(3) {
            let a = sub(w[1].map(f64::from), w[0].map(f64::from));
            let b = sub(w[2].map(f64::from), w[1].map(f64::from));
            if len(a) > 0.0 && len(b) > 0.0 {
                sum += angle_deg(a, b);
                n += 1;
            }
        }
    }
    if n == 0 {
        0.0
    } else {
        sum / n as f64
    }
}

fn groom_side(inp: &meshforge::strands::Curves, out: &meshforge::strands::Curves, target: Option<f64>) -> Result<Value, String> {
    use meshforge::strands::metrics::{density_stats, length_stats};
    if inp.len() != out.len() {
        return Err(format!("groomed strand count {} differs from the input's {}", out.len(), inp.len()));
    }
    let n = out.len();
    let mut root_disp = 0.0f64;
    let mut len_change = 0.0f64;
    for i in 0..n {
        let (a, b) = (inp.strand(i)[0], out.strand(i)[0]);
        root_disp = root_disp.max(len(sub(a.map(f64::from), b.map(f64::from))));
        let (li, lo) = (inp.strand_length(i) as f64, out.strand_length(i) as f64);
        if li > 0.0 {
            len_change = len_change.max((lo - li).abs() / li);
        }
    }
    let tips: Vec<Point3> = (0..n).map(|i| *out.strand(i).last().unwrap_or(&[0.0; 3])).collect();
    let roots: Vec<Point3> = (0..n).map(|i| out.strand(i)[0]).collect();
    let (dt, dr) = (density_stats(&tips, 1), density_stats(&roots, 1));
    let l = length_stats(out);
    let mut v = json!({
        "strands": n,
        "points_per_strand": out.uniform_points(),
        "root_disp_max": r(root_disp),
        "length_change_rel_max": r(len_change),
        "length_min": r(l.min), "length_mean": r(l.mean), "length_max": r(l.max),
        "turn_deg_in": r(mean_turn_deg(inp)),
        "turn_deg_out": r(mean_turn_deg(out)),
        "tip_spacing_over_root_spacing": r(dt.mean_spacing / dr.mean_spacing.max(1e-30)),
    });
    if let Some(t) = target {
        v["length_err_max"] = json!(r((l.max - t).abs().max((l.min - t).abs())));
    }
    Ok(v)
}

fn groom_case(case: &Value, bdir: &Path, mdir: &Path) -> Result<(Value, String, String, Vec<String>), String> {
    use meshforge_bench::curvefile::CurveFile;
    let name = case["name"].as_str().unwrap_or("?");
    let steps: Vec<&str> = case["op_params"]["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s["op"].as_str())
        .collect();
    let target = case["op_params"]["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .filter(|s| s["op"] == "trim")
        .find_map(|s| s["length"].as_f64());
    let side = |dir: &Path| -> Result<Value, String> {
        let i = CurveFile::read(&dir.join(format!("{name}.input.mfhc")))?.to_curves();
        let o = CurveFile::read(&dir.join(format!("{name}.mfhc")))?.to_curves();
        groom_side(&i, &o, target)
    };
    let (b, m) = (side(bdir)?, side(mdir)?);
    let num = |v: &Value, k: &str| v[k].as_f64().unwrap_or(f64::NAN);
    let le = |a: f64, b: f64| a <= b;
    let mut notes = vec!["each side grooms its own generated input: changes are compared, not points".to_string()];
    let mut worse = Vec::new();
    let (rm, rb) = (num(&m, "root_disp_max"), num(&b, "root_disp_max"));
    if !le(rm, rb.max(1e-6)) {
        worse.push(format!("roots moved {rm:.2e} (Blender {rb:.2e})"));
    }
    let shape_only = steps.iter().all(|s| matches!(*s, "smooth" | "straighten"));
    let mut judged = true;
    if target.is_some() {
        let (lm, lb) = (num(&m, "length_err_max"), num(&b, "length_err_max"));
        if !le(lm, lb.max(1e-5)) {
            worse.push(format!("length error {lm:.2e} (Blender {lb:.2e})"));
        }
    } else if shape_only {
        let (cm, cb) = (num(&m, "length_change_rel_max"), num(&b, "length_change_rel_max"));
        if !le(cm, cb.max(1e-4)) {
            worse.push(format!("length change {cm:.2e} (Blender {cb:.2e})"));
        }
        let ratio = |v: &Value| num(v, "turn_deg_out") / num(v, "turn_deg_in").max(1e-12);
        let (sm, sb) = (ratio(&m), ratio(&b));
        notes.push(format!("curvature kept: {sm:.3} of the input's (Blender {sb:.3})"));
        if !le(sm, sb * 1.25) {
            worse.push(format!("smooths less: curvature ratio {sm:.3} vs Blender {sb:.3}"));
        }
    } else {
        judged = false;
        notes.push(format!(
            "clump strength: tip spacing / root spacing {:.3} (Blender {:.3}); judged on renders by the council",
            num(&m, "tip_spacing_over_root_spacing"),
            num(&b, "tip_spacing_over_root_spacing")
        ));
    }
    let summary = format!(
        "roots moved {:.1e} / {:.1e}, length {:.4}..{:.4} / {:.4}..{:.4}, turn {:.2}°->{:.2}° / {:.2}°->{:.2}°, tips/roots spacing {:.3} / {:.3} (ours / Blender)",
        rm, rb,
        num(&m, "length_min"), num(&m, "length_max"), num(&b, "length_min"), num(&b, "length_max"),
        num(&m, "turn_deg_in"), num(&m, "turn_deg_out"), num(&b, "turn_deg_in"), num(&b, "turn_deg_out"),
        num(&m, "tip_spacing_over_root_spacing"), num(&b, "tip_spacing_over_root_spacing"),
    );
    let verdict = if !worse.is_empty() {
        notes.extend(worse);
        "differs"
    } else if judged {
        notes.push("no measure worse than Blender's".into());
        "within tolerance"
    } else {
        "reported (council)"
    };
    if let Some(n) = case.get("quality").and_then(|q| q["note"].as_str()) {
        notes.push(n.to_string());
    }
    Ok((json!({ "blender": b, "meshforge": m }), summary, verdict.to_string(), notes))
}

// ---------------------------------------------------------------------------
// 0.3.0 cases: both results against a reference surface; STL export.
// ---------------------------------------------------------------------------

struct RefResult {
    json: Value,
    summary: String,
    verdict: String,
    notes: Vec<String>,
}

fn bad_edges(t: &Topology) -> usize {
    t.boundary_edges + t.nonmanifold_edges + t.misoriented_edges
}

/// Both results against the case's reference surface (`<case>.reference.mfbq`,
/// built by meshforge-bench from the analytic shape, see README "New ops").
/// Verdict when the two results do not match each other: **within tolerance**
/// when ours is no worse than Blender's against the reference (Hausdorff and
/// normal mean within `tol_vs_reference_ratio`, default 1.05, plus the match
/// floor; no more bad edges; no more flipped faces; volume error no larger),
/// else **differs**.
fn vs_reference(
    g: &Geo,
    b: &MeshFile,
    m: &MeshFile,
    rf: &MeshFile,
    samples: usize,
    t: &Tol,
    case: &Value,
) -> Result<RefResult, String> {
    let ratio = case["quality"]["tol_vs_reference_ratio"]
        .as_f64()
        .unwrap_or(1.05);
    let rm = mesh(rf)?;
    let opts = QualityOptions {
        samples,
        ..Default::default()
    };
    let qb = compare(&rm, &mesh(b)?, &opts);
    let qm = compare(&rm, &mesh(m)?, &opts);
    let (hb, hm) = (qb.hausdorff as f64 * 100.0, qm.hausdorff as f64 * 100.0);
    let (mb, mm) = (qb.mean as f64 * 100.0, qm.mean as f64 * 100.0);
    let (nb, nm) = (qb.normal_dev_mean_deg as f64, qm.normal_dev_mean_deg as f64);
    // Volumes against the reference's (a polygon soup's divergence sum is
    // exact for a closed surface even when its patches are not welded).
    let vr = signed_volume(&rf.pos, rf);
    let vol = |f: &MeshFile, tp: &Topology| tp.closed().then(|| signed_volume(&f.pos, f));
    let (vb, vm) = (vol(b, &g.tb), vol(m, &g.tm));
    let rel = |v: Option<f64>| v.map(|v| (v - vr).abs() / vr.abs().max(1e-300));
    let json = json!({
        "reference": case["quality"]["reference"],
        "reference_triangles": qb.triangles_reference,
        "blender": qrep(&qb),
        "meshforge": qrep(&qm),
        "volume": { "reference": vr, "blender": vb, "meshforge": vm,
                    "blender_rel_err": rel(vb).map(r), "meshforge_rel_err": rel(vm).map(r) },
    });
    let summary = format!(
        " · vs reference: H {}% / {}%, mean {}% / {}%, normal mean {:.3}° / {:.3}°{} (ours / Blender)",
        fmt_pct(hm),
        fmt_pct(hb),
        fmt_pct(mm),
        fmt_pct(mb),
        nm,
        nb,
        match (rel(vm), rel(vb)) {
            (Some(a), Some(c)) => format!(", vol err {a:.1e} / {c:.1e}"),
            (Some(a), None) => format!(", vol err {a:.1e} / – (Blender's not closed)"),
            _ => String::new(),
        }
    );
    let mut why = Vec::new();
    if bad_edges(&g.tm) > bad_edges(&g.tb) {
        why.push(format!(
            "ours has more open/non-manifold/mis-wound edges ({} vs {})",
            bad_edges(&g.tm),
            bad_edges(&g.tb)
        ));
    }
    if hm > hb * ratio + t.match_h {
        why.push(format!(
            "Hausdorff to the reference {}% > Blender's {}% x {ratio}",
            fmt_pct(hm),
            fmt_pct(hb)
        ));
    }
    if mm > mb * ratio + t.match_h {
        why.push(format!(
            "mean distance to the reference {}% > Blender's {}% x {ratio}",
            fmt_pct(mm),
            fmt_pct(mb)
        ));
    }
    if nm > nb * ratio + 0.01 {
        why.push(format!(
            "normal mean vs reference {nm:.3}° > Blender's {nb:.3}° x {ratio}"
        ));
    }
    if qm.flipped_faces > qb.flipped_faces {
        why.push(format!(
            "{} of our faces face away from the reference (Blender {})",
            qm.flipped_faces, qb.flipped_faces
        ));
    }
    if let (Some(a), Some(c)) = (rel(vm), rel(vb)) {
        if a > c * ratio + 1e-6 {
            why.push(format!("volume error {a:.1e} > Blender's {c:.1e}"));
        }
    }
    let (verdict, notes) = if why.is_empty() {
        let mut n = vec![format!(
            "no worse than Blender against the reference: H {}% vs {}%, normal mean {nm:.3}° vs {nb:.3}°",
            fmt_pct(hm),
            fmt_pct(hb)
        )];
        if bad_edges(&g.tb) > bad_edges(&g.tm) {
            n.push(format!(
                "Blender's result has {} open/non-manifold edges, ours {}",
                bad_edges(&g.tb),
                bad_edges(&g.tm)
            ));
        }
        ("within tolerance".to_string(), n)
    } else {
        ("differs".to_string(), why)
    };
    let mut notes = notes;
    if let Some(n) = case["quality"]["note"].as_str() {
        notes.push(n.to_string());
    }
    Ok(RefResult {
        json,
        summary,
        verdict,
        notes,
    })
}

/// stl_import: both sides must have read the same bytes (sha256 in their
/// results files). `false` when the hashes differ or either is missing.
fn same_input_note(dir: &Path, name: &str) -> (bool, String) {
    let sha = |file: &str| -> Option<String> {
        let v: Value = serde_json::from_slice(&std::fs::read(dir.join(file)).ok()?).ok()?;
        v["cases"]
            .as_array()?
            .iter()
            .find(|c| c["name"].as_str() == Some(name))?["extra"]["input_sha256"]
            .as_str()
            .map(str::to_string)
    };
    match (sha("blender.json"), sha("meshforge.json")) {
        (Some(a), Some(b)) if a == b => (
            true,
            format!("both imported the same file (sha256 {})", &a[..12.min(a.len())]),
        ),
        (Some(a), Some(b)) => (
            false,
            format!("input files differ: Blender {a}, meshforge {b}; the results are not comparable"),
        ),
        _ => (
            false,
            "input sha256 missing from blender.json or meshforge.json: cannot show both read the same file".into(),
        ),
    }
}

struct StlFile {
    tris: Vec<[[f32; 3]; 3]>,
    normals: Vec<[f32; 3]>,
    bytes: usize,
}

/// A binary STL, read with our own minimal reader (not meshforge's importer).
fn read_stl(b: &[u8]) -> Result<StlFile, String> {
    if b.len() < 84 {
        return Err("STL shorter than its header".into());
    }
    let n = u32::from_le_bytes([b[80], b[81], b[82], b[83]]) as usize;
    if b.len() != 84 + 50 * n {
        return Err(format!(
            "not a binary STL: {} bytes for {n} triangles",
            b.len()
        ));
    }
    let f = |o: usize| f32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
    let v = |o: usize| [f(o), f(o + 4), f(o + 8)];
    let mut s = StlFile {
        tris: Vec::with_capacity(n),
        normals: Vec::with_capacity(n),
        bytes: b.len(),
    };
    for k in 0..n {
        let o = 84 + 50 * k;
        s.normals.push(v(o));
        s.tris.push([v(o + 12), v(o + 24), v(o + 36)]);
    }
    Ok(s)
}

struct StlCheck {
    json: Value,
    q: QualityReport,
    topo: Topology,
    verts: usize,
    tris: usize,
    off_vertex: usize,
    normal_max: f64,
    zero_normals: usize,
}

fn check_stl(
    s: &StlFile,
    inp: &MeshFile,
    inp_mesh: &Mesh,
    samples: usize,
) -> Result<StlCheck, String> {
    use std::collections::HashMap;
    let key = |p: &[f32; 3]| p.map(f32::to_bits);
    let input_pos: std::collections::HashSet<[u32; 3]> = inp.pos.iter().map(key).collect();
    let mut id: HashMap<[u32; 3], u32> = HashMap::new();
    let mut w = MeshFile::default();
    let (mut off_vertex, mut zero_normals, mut normal_max) = (0usize, 0usize, 0f64);
    for (t, n) in s.tris.iter().zip(&s.normals) {
        for p in t {
            if !input_pos.contains(&key(p)) {
                off_vertex += 1;
            }
            let next = w.pos.len() as u32;
            let i = *id.entry(key(p)).or_insert(next);
            if i == next {
                w.pos.push(*p);
            }
            w.corners.push(i);
        }
        w.sizes.push(3);
        let d = |a: [f32; 3], b: [f32; 3]| [0, 1, 2].map(|k| b[k] as f64 - a[k] as f64);
        let c = cross(d(t[0], t[1]), d(t[0], t[2]));
        let sn = n.map(|x| x as f64);
        if len(sn) == 0.0 {
            zero_normals += 1;
        } else if len(c) > 0.0 {
            normal_max = normal_max.max(angle_deg(c, sn));
        }
    }
    let tp = Topology::of(&w);
    let q = compare(
        inp_mesh,
        &mesh(&w)?,
        &QualityOptions {
            samples,
            ..Default::default()
        },
    );
    let json = json!({
        "bytes": s.bytes,
        "triangles": s.tris.len(),
        "welded_vertices": w.pos.len(),
        "corners_not_on_an_input_vertex": off_vertex,
        "facet_normal_max_err_deg": r(normal_max),
        "zero_facet_normals": zero_normals,
        "welded_topology": topo(&tp),
        "vs_input": qrep(&q),
    });
    Ok(StlCheck {
        json,
        q,
        topo: tp,
        verts: w.pos.len(),
        tris: s.tris.len(),
        off_vertex,
        normal_max,
        zero_normals,
    })
}

fn stl_case(
    name: &str,
    bdir: &Path,
    mdir: &Path,
    inp: &MeshFile,
    samples: usize,
    t: &Tol,
) -> Result<(Value, String, String, Vec<String>), String> {
    let rd = |p: PathBuf| std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()));
    let sb = read_stl(&rd(bdir.join(format!("{name}.stl")))?)?;
    let sm = read_stl(&rd(mdir.join(format!("{name}.stl")))?)?;
    let inp_mesh = mesh(inp)?;
    let want_tris: usize = inp.sizes.iter().map(|&s| s as usize - 2).sum();
    let inp_closed = Topology::of(inp).closed();
    let cb = check_stl(&sb, inp, &inp_mesh, samples)?;
    let cm = check_stl(&sm, inp, &inp_mesh, samples)?;
    let ok = |c: &StlCheck| {
        c.q.hausdorff as f64 * 100.0 <= t.match_h
            && c.q.flipped_faces == 0
            && c.tris == want_tris
            && c.verts == inp.pos.len()
            && c.off_vertex == 0
            && c.topo.closed() == inp_closed
            && c.zero_normals == 0
            && c.normal_max <= t.match_n
    };
    let metrics = json!({
        "expected_triangles": want_tris,
        "input_vertices": inp.pos.len(),
        "blender": cb.json,
        "meshforge": cm.json,
        "size_ratio_ours_over_blender": r(sm.bytes as f64 / sb.bytes as f64),
    });
    let mut notes = Vec::new();
    for (who, c) in [("ours", &cm), ("Blender", &cb)] {
        if c.zero_normals > 0 {
            notes.push(format!("{who}: {} zero facet normals", c.zero_normals));
        }
        if c.normal_max > t.match_n {
            notes.push(format!(
                "{who}: facet normals off by up to {:.3}°",
                c.normal_max
            ));
        }
        if c.q.flipped_faces > 0 {
            notes.push(format!(
                "{who}: {} triangles wound against the input",
                c.q.flipped_faces
            ));
        }
    }
    let v = if ok(&cb) && ok(&cm) {
        "match"
    } else if ok(&cm) {
        notes.push("ours writes the input exactly; Blender's file differs".into());
        "within tolerance"
    } else {
        "differs"
    };
    let summary = format!(
        "read back vs input: H {}% / {}%, flipped {} / {}, facet normal err {:.1e}° / {:.1e}°, welded {} / {} (ours / Blender) · V {} / {}, tris {} / {} (want {want_tris}) · size {:.2} / {:.2} MB",
        fmt_pct(cm.q.hausdorff as f64 * 100.0),
        fmt_pct(cb.q.hausdorff as f64 * 100.0),
        cm.q.flipped_faces,
        cb.q.flipped_faces,
        cm.normal_max,
        cb.normal_max,
        if cm.topo.closed() { "closed" } else { "open" },
        if cb.topo.closed() { "closed" } else { "open" },
        cm.verts,
        cb.verts,
        cm.tris,
        cb.tris,
        sm.bytes as f64 / 1e6,
        sb.bytes as f64 / 1e6,
    );
    Ok((metrics, summary, v.into(), notes))
}

fn main() -> ExitCode {
    let a = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let bytes = match std::fs::read(&a.cases) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("{}: {e}", a.cases);
            return ExitCode::from(2);
        }
    };
    let doc: Value = match serde_json::from_slice(&bytes) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{}: {e}", a.cases);
            return ExitCode::from(2);
        }
    };
    let root = Path::new(&a.cases)
        .canonicalize()
        .ok()
        .and_then(|p| p.parent().and_then(|d| d.parent()).map(Path::to_path_buf))
        .unwrap_or_default();
    let cases: Vec<&Value> = doc["cases"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["status"].as_str() != Some("planned"))
        .filter(|c| if a.case.is_empty() { c["status"].as_str() != Some("reference") } else { a.case.iter().any(|n| c["name"].as_str() == Some(n)) })
        .collect();
    let mut out = Vec::new();
    let mut failed = false;
    for c in cases {
        let t0 = Instant::now();
        let name = c["name"].as_str().unwrap_or("?");
        let mut e = std::panic::catch_unwind(|| run(c, &a.dir, &root, a.samples))
            .unwrap_or_else(|_| Err("panic".into()))
            .unwrap_or_else(
                |err| json!({ "name": name, "op": c["op"], "status": "error", "error": err }),
            );
        e["check_ms"] = json!((t0.elapsed().as_secs_f64() * 1000.0).round());
        if e["status"] != "ok" {
            failed = true;
        }
        println!(
            "QUALITY {name:<26} {:<16} {}",
            e["verdict"]
                .as_str()
                .unwrap_or(e["status"].as_str().unwrap_or("?")),
            e["summary"].as_str().or(e["error"].as_str()).unwrap_or("")
        );
        out.push(e);
    }
    let res = json!({
        "schema": SCHEMA,
        "cases_sha256": meshforge_bench_sha(&bytes),
        "samples": a.samples,
        "cases": out,
    });
    let path = a.out.clone().unwrap_or_else(|| a.dir.join("quality.json"));
    if let Err(e) = std::fs::write(
        &path,
        serde_json::to_string_pretty(&res).expect("json") + "\n",
    ) {
        eprintln!("{}: {e}", path.display());
        return ExitCode::from(1);
    }
    if failed {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn meshforge_bench_sha(b: &[u8]) -> String {
    meshforge_bench::sha256::hex(b)
}

// ---------------------------------------------------------------------------
// Bakes: images compared inside the UV coverage mask.
// ---------------------------------------------------------------------------

/// A `.f32` bake dump: `w, h, channels` (u32 LE), floats, then a u8 mask.
#[derive(Clone)]
struct Raw {
    w: usize,
    h: usize,
    c: usize,
    data: Vec<f32>,
    mask: Vec<u8>,
}

fn load_raw(p: &Path) -> Result<Raw, String> {
    let b = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let u = |i: usize| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap()) as usize;
    if b.len() < 12 {
        return Err(format!("{}: short file", p.display()));
    }
    let (w, h, c) = (u(0), u(1), u(2));
    let n = w * h;
    if !(c == 1 || c == 3) || b.len() != 12 + n * c * 4 + n {
        return Err(format!("{}: bad size or channels", p.display()));
    }
    let data = b[12..12 + n * c * 4]
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
        .collect();
    Ok(Raw { w, h, c, data, mask: b[12 + n * c * 4..].to_vec() })
}

fn bake_case(case: &Value, bdir: &Path, mdir: &Path, root: &Path) -> Result<Value, String> {
    use meshforge::bake::{psnr_masked, ssim_masked, MASK_BAKED};
    let name = case["name"].as_str().unwrap_or("?");
    let op = case["op"].as_str().unwrap_or("?");
    let bp = bdir.join(format!("{name}.f32"));
    let mp = mdir.join(format!("{name}.f32"));
    for p in [&bp, &mp] {
        if !p.exists() {
            return Ok(json!({ "name": name, "op": op, "status": "missing",
                              "error": format!("{} not found", p.display()) }));
        }
    }
    // RGB maps (lightmaps): channel 0.
    let ch0 = |r: Raw| -> Raw {
        if r.c == 1 {
            return r;
        }
        let data = r.data.chunks(r.c).map(|p| p[0]).collect();
        Raw { w: r.w, h: r.h, c: 1, data, mask: r.mask }
    };
    let (bfull, mfull) = (load_raw(&bp)?, load_raw(&mp)?);
    if (bfull.w, bfull.h, bfull.c) != (mfull.w, mfull.h, mfull.c) {
        return Err(format!("{name}: image sizes differ"));
    }
    // `quality.clamp` (scene lightmaps): PSNR and SSIM on min(value, clamp),
    // so a few very bright texels (point lights inside lamp housings) do not
    // decide the score; the full-range metrics below keep them.
    let clamp = case["quality"]["clamp"].as_f64().map(|x| x as f32);
    let clamped = |r: Raw| -> Raw {
        match clamp {
            Some(c) => Raw { data: r.data.iter().map(|&v| v.min(c)).collect(), ..r },
            None => r,
        }
    };
    let (b, m) = (clamped(ch0(bfull.clone())), clamped(ch0(mfull.clone())));
    // Our coverage (texel centres inside UV triangles), shrunk by one texel
    // so texels on a UV border, where the two rasterisers may disagree, are
    // left out.
    let (w, h) = (m.w, m.h);
    let mut mask = vec![false; w * h];
    for y in 1..h.saturating_sub(1) {
        for x in 1..w.saturating_sub(1) {
            let i = y * w + x;
            mask[i] = [i, i - 1, i + 1, i - w, i + w].iter().all(|&j| m.mask[j] == MASK_BAKED);
        }
    }
    let texels = mask.iter().filter(|&&x| x).count();
    let pair = |a: &[f32], r: &[f32]| -> Value {
        json!({ "psnr_db": psnr_masked(a, r, &mask).map(r6), "ssim": ssim_masked(a, r, &mask, w, h).map(r6) })
    };
    let mean = |a: &[f32]| {
        a.iter().zip(&mask).filter(|(_, &k)| k).map(|(&v, _)| v as f64).sum::<f64>() / texels.max(1) as f64
    };
    // Chart-border texels: ours baked, outside the interior mask (left out
    // of PSNR; the rasterisers' coverage rules differ there).
    let border: Vec<bool> = (0..w * h).map(|i| m.mask[i] == MASK_BAKED && !mask[i]).collect();
    let border_n = border.iter().filter(|&&b| b).count();
    // Full range, every channel (clamped rows only): the relative error of
    // the mean per channel and the share of texels where one side is 0 and
    // the other is not, on interior texels; and the relative error of the
    // channel-0 mean on border texels.
    let full = |a: &Raw, r: &Raw| -> Value {
        let c = a.c;
        let mut sa = vec![0f64; c];
        let mut sr = vec![0f64; c];
        let mut zero = 0usize;
        for (i, _) in mask.iter().enumerate().filter(|(_, &k)| k) {
            for k in 0..c {
                sa[k] += a.data[i * c + k] as f64;
                sr[k] += r.data[i * c + k] as f64;
            }
            let (za, zr) = (a.data[i * c] <= 0.0, r.data[i * c] <= 0.0);
            zero += (za != zr) as usize;
        }
        let rel: Vec<f64> = (0..c).map(|k| r6(if sr[k] > 0.0 { sa[k] / sr[k] - 1.0 } else { f64::NAN })).collect();
        let (mut ba, mut br) = (0f64, 0f64);
        for (i, _) in border.iter().enumerate().filter(|(_, &b)| b) {
            ba += a.data[i * c] as f64;
            br += r.data[i * c] as f64;
        }
        json!({
            "rel_mean_error": rel,
            "zero_mismatch": r6(zero as f64 / texels.max(1) as f64),
            "border_texels": border_n,
            "border_mean_error": r6(if br > 0.0 { ba / br - 1.0 } else { f64::NAN }),
        })
    };
    let mut metrics = json!({
        "texels": texels,
        "mean": { "meshforge": r6(mean(&m.data)), "blender": r6(mean(&b.data)) },
        "meshforge_vs_blender": pair(&m.data, &b.data),
    });
    let mut notes = vec![
        "mask: texels whose centre and 4 neighbours lie in a UV triangle (margin and UV borders excluded)".to_string(),
    ];
    if let Some(c) = clamp {
        metrics["clamp"] = json!(c);
        metrics["full_range"] = json!({ "meshforge_vs_blender": full(&mfull, &bfull) });
        notes.push(format!(
            "PSNR/SSIM on min(value, {c}); full_range: relative mean error per channel and the share of texels where one side is 0 and the other is not, unclamped"
        ));
    }
    let mut verdict = "unjudged (no reference)".to_string();
    let mut summary = format!(
        "ours vs Blender PSNR {:.2} dB, SSIM {:.4}; mean {:.4} / {:.4} (ours {:+.1}%)",
        metrics["meshforge_vs_blender"]["psnr_db"].as_f64().unwrap_or(f64::NAN),
        metrics["meshforge_vs_blender"]["ssim"].as_f64().unwrap_or(f64::NAN),
        mean(&m.data),
        mean(&b.data),
        100.0 * (mean(&m.data) / mean(&b.data) - 1.0)
    );
    if let Some(c) = clamp {
        let f = &metrics["full_range"]["meshforge_vs_blender"];
        summary += &format!(
            " (clamped at {c}); full range: mean error {} per channel, one side 0 on {:.2}% of texels; border texels mean error {:+.1}%",
            f["rel_mean_error"]
                .as_array()
                .map(|v| v.iter().map(|x| format!("{:+.1}%", 100.0 * x.as_f64().unwrap_or(f64::NAN))).collect::<Vec<_>>().join("/"))
                .unwrap_or_default(),
            100.0 * f["zero_mismatch"].as_f64().unwrap_or(f64::NAN),
            100.0 * f["border_mean_error"].as_f64().unwrap_or(f64::NAN)
        );
    }
    if let Some(rc) = case["quality"]["reference_case"].as_str() {
        let (rb, sb) = ref_file(bdir, "blender", rc);
        let (rm, sm) = ref_file(mdir, "meshforge", rc);
        let refs_set = std::env::var_os("MESHFORGE_BENCH_REFS").is_some();
        // A reference that is there but unusable leaves the row unjudged.
        let load_ref = |p: &Path| -> Result<Raw, String> {
            let r = clamped(ch0(load_raw(p).map_err(|e| format!("reference unreadable: {e}"))?));
            if (r.w, r.h) != (w, h) {
                return Err(format!("reference size mismatch: {} ({}x{}, row {w}x{h})", p.display(), r.w, r.h));
            }
            Ok(r)
        };
        if rb.exists() {
            let (sums, sums_status) = match listed_ref_sums(root) {
                Ok(m) => (m, json!({ "status": "ok" })),
                Err(e) => {
                    // Never a check that quietly does nothing: no sums file, no claim.
                    notes.push(format!(
                        "refs/SHA256SUMS not readable ({e}): references not verified, no claim against them"
                    ));
                    (Default::default(), json!({ "status": "missing", "error": e }))
                }
            };
            let mut check = json!({ "blender": ref_check(&rb, sb, "blender", rc, &sums) });
            if rm.exists() {
                check["meshforge"] = ref_check(&rm, sm, "meshforge", rc, &sums);
                if sb != sm {
                    notes.push(format!(
                        "references come from different places: Blender's from {sb} ({}), ours from {sm} ({})",
                        rb.display(),
                        rm.display()
                    ));
                }
            }
            for side in ["blender", "meshforge"] {
                if check[side]["matches"] == json!(false) {
                    notes.push(format!(
                        "ref sha differs from refs/SHA256SUMS: {} (no claim against it until its sum is committed)",
                        check[side]["path"].as_str().unwrap_or("?")
                    ));
                } else if check[side].is_object() && check[side]["listed_sha256"].is_null() && sums_status["status"] == "ok" {
                    notes.push(format!(
                        "reference {} is not listed in refs/SHA256SUMS (not verified)",
                        check[side]["path"].as_str().unwrap_or("?")
                    ));
                }
            }
            check["sums"] = sums_status;
            metrics["reference_check"] = check;
            match load_ref(&rb) {
                Err(e) => notes.push(format!("{e}: not judged")),
                Ok(r) => {
                    let pb = pair(&b.data, &r.data);
                    let pm = pair(&m.data, &r.data);
                    let (qb, qm) = (
                        pb["psnr_db"].as_f64().unwrap_or(f64::NAN),
                        pm["psnr_db"].as_f64().unwrap_or(f64::NAN),
                    );
                    let tol_db = case["quality"]["tol_psnr_db"].as_f64().unwrap_or(0.0);
                    metrics["vs_blender_reference"] = json!({ "case": rc, "meshforge": pm, "blender": pb });
                    if clamp.is_some() {
                        if let Ok(rf) = load_raw(&rb) {
                            if (rf.w, rf.h, rf.c) == (mfull.w, mfull.h, mfull.c) {
                                metrics["full_range"]["vs_blender_reference"] =
                                    json!({ "meshforge": full(&mfull, &rf), "blender": full(&bfull, &rf) });
                            }
                        }
                    }
                    summary += &format!(" · vs Blender's converged ref: PSNR {qm:.2} / {qb:.2} dB (ours / Blender)");
                    if !rm.exists() {
                        notes.push(format!(
                            "our reference {rc} not found (looked at {}): references not compared, so a denoised row cannot claim; rebuild: bench-blender/refs/README.md",
                            rm.display()
                        ));
                    } else {
                        match load_ref(&rm) {
                            Err(e) => notes.push(format!("{e}: references not compared, so a denoised row cannot claim")),
                            Ok(r2) => {
                                if clamp.is_some() {
                                    if let (Ok(a), Ok(r)) = (load_raw(&rm), load_raw(&rb)) {
                                        if (a.w, a.h, a.c) == (r.w, r.h, r.c) {
                                            metrics["full_range"]["references_agree"] = full(&a, &r);
                                        }
                                    }
                                }
                                metrics["vs_meshforge_reference"] = json!({ "case": rc,
                                    "meshforge": pair(&m.data, &r2.data), "blender": pair(&b.data, &r2.data),
                                    "references_agree": pair(&r2.data, &r.data) });
                                summary += &format!(
                                    "; refs agree {:.2} dB",
                                    metrics["vs_meshforge_reference"]["references_agree"]["psnr_db"].as_f64().unwrap_or(f64::NAN)
                                );
                            }
                        }
                    }
                    verdict = if qm.is_nan() || qb.is_nan() {
                        "unjudged (no reference)"
                    } else if qm >= qb - tol_db {
                        "within tolerance"
                    } else {
                        "differs"
                    }
                    .to_string();
                    notes.push(format!("judged by PSNR against Blender's converged bake ({rc}); tolerance {tol_db} dB"));
                }
            }
        } else {
            // Never a silent fallback to another reference: say which file is missing.
            notes.push(missing_ref_note(rc, &rb, refs_set));
            eprintln!("bench-quality: {name}: reference {rc} not found at {}: row unjudged", rb.display());
        }
    }
    Ok(json!({
        "name": name, "op": op, "status": "ok", "checked": checked_for(op),
        "summary": summary, "verdict": verdict, "notes": notes, "metrics": metrics,
    }))
}

fn r6(x: f64) -> f64 {
    if x.is_finite() { (x * 1e6).round() / 1e6 } else { x }
}

/// Coverage mask of our bake shrunk by one texel (UV borders excluded).
fn inner_mask(m: &Raw) -> Vec<bool> {
    use meshforge::bake::MASK_BAKED;
    let (w, h) = (m.w, m.h);
    let mut mask = vec![false; w * h];
    for y in 1..h.saturating_sub(1) {
        for x in 1..w.saturating_sub(1) {
            let i = y * w + x;
            mask[i] = [i, i - 1, i + 1, i - w, i + w].iter().all(|&j| m.mask[j] == MASK_BAKED);
        }
    }
    mask
}

fn decode_n(d: &[f32], i: usize) -> [f64; 3] {
    let v = [0, 1, 2].map(|k| d[i * 3 + k] as f64 * 2.0 - 1.0);
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-12);
    v.map(|x| x / l)
}

fn angle_stats(mut a: Vec<f64>) -> Value {
    if a.is_empty() {
        return json!(null);
    }
    a.sort_by(|x, y| x.total_cmp(y));
    let mean = a.iter().sum::<f64>() / a.len() as f64;
    let p95 = a[((a.len() as f64 * 0.95) as usize).min(a.len() - 1)];
    json!({ "mean_deg": r6(mean), "p95_deg": r6(p95), "max_deg": r6(*a.last().unwrap()), "texels": a.len() })
}

fn normal_case(case: &Value, bdir: &Path, mdir: &Path) -> Result<Value, String> {
    let name = case["name"].as_str().unwrap_or("?");
    let op = case["op"].as_str().unwrap_or("?");
    let bp = bdir.join(format!("{name}.f32"));
    let mp = mdir.join(format!("{name}.f32"));
    for p in [&bp, &mp] {
        if !p.exists() {
            return Ok(json!({ "name": name, "op": op, "status": "missing",
                              "error": format!("{} not found", p.display()) }));
        }
    }
    let (b, m) = (load_raw(&bp)?, load_raw(&mp)?);
    if (b.w, b.h, b.c) != (m.w, m.h, m.c) || m.c != 3 {
        return Err(format!("{name}: image sizes or channels differ"));
    }
    let mask = inner_mask(&m);
    let ang = |a: [f64; 3], c: [f64; 3]| (a[0] * c[0] + a[1] * c[1] + a[2] * c[2]).clamp(-1.0, 1.0).acos().to_degrees();
    let diffs: Vec<f64> = (0..m.w * m.h).filter(|&i| mask[i]).map(|i| ang(decode_n(&m.data, i), decode_n(&b.data, i))).collect();
    let vs = angle_stats(diffs);
    let q = &case["quality"];
    let (tm, tp) = (q["tol_mean_deg"].as_f64().unwrap_or(1.0), q["tol_p95_deg"].as_f64().unwrap_or(3.0));
    let (mean, p95) = (vs["mean_deg"].as_f64().unwrap_or(f64::NAN), vs["p95_deg"].as_f64().unwrap_or(f64::NAN));
    let mut metrics = json!({ "meshforge_vs_blender": vs });
    let mut summary = format!("ours vs Blender: mean {mean:.3}°, p95 {p95:.3}°");
    let mut notes = vec![
        "mask: texels whose centre and 4 neighbours lie in a UV triangle (margin and UV borders excluded)".to_string(),
    ];
    let mut verdict = if mean <= tm && p95 <= tp { "within tolerance" } else { "differs" }.to_string();
    if q["analytic_terrain"].as_bool() == Some(true) {
        // Object space: the analytic normal of the high terrain under the
        // texel (vertical projection from the texel's UV, which is planar:
        // x = u·s − s/2, y = s/2 − v·s), for both sides.
        let h = &case["op_params"]["high"];
        let (amp, detail) = (h["amp"].as_f64().unwrap_or(0.3), h["detail"].as_f64().unwrap_or(0.0));
        let s = case["input"]["params"]["size"].as_f64().unwrap_or(2.0);
        let z = |x: f64, y: f64| {
            let mut z = amp * ((3.0 * x + 0.5).sin() * (2.5 * y).cos() + 0.5 * (7.0 * x).sin() * (6.0 * y + 1.0).sin()
                + 0.25 * (11.0 * x - 9.0 * y).cos());
            if detail != 0.0 {
                z += detail * ((40.0 * x).sin() * (37.0 * y).sin() + 0.5 * (90.0 * x + 60.0 * y).sin());
            }
            z
        };
        let refn = |i: usize| {
            let (u, v) = (((i % m.w) as f64 + 0.5) / m.w as f64, ((i / m.w) as f64 + 0.5) / m.h as f64);
            let (x, y) = (u * s - s / 2.0, s / 2.0 - v * s);
            let e = 1e-5;
            let (dx, dy) = ((z(x + e, y) - z(x - e, y)) / (2.0 * e), (z(x, y + e) - z(x, y - e)) / (2.0 * e));
            let l = (dx * dx + dy * dy + 1.0).sqrt();
            [-dx / l, -dy / l, 1.0 / l]
        };
        let idx: Vec<usize> = (0..m.w * m.h).filter(|&i| mask[i]).collect();
        let am = angle_stats(idx.iter().map(|&i| ang(decode_n(&m.data, i), refn(i))).collect());
        let ab = angle_stats(idx.iter().map(|&i| ang(decode_n(&b.data, i), refn(i))).collect());
        summary += &format!(
            " · vs analytic normal: mean {:.3}° / {:.3}°, p95 {:.3}° / {:.3}° (ours / Blender)",
            am["mean_deg"].as_f64().unwrap_or(f64::NAN), ab["mean_deg"].as_f64().unwrap_or(f64::NAN),
            am["p95_deg"].as_f64().unwrap_or(f64::NAN), ab["p95_deg"].as_f64().unwrap_or(f64::NAN)
        );
        let better = am["mean_deg"].as_f64() <= ab["mean_deg"].as_f64().map(|x| x * 1.0001)
            && am["p95_deg"].as_f64() <= ab["p95_deg"].as_f64().map(|x| x * 1.0001);
        metrics["vs_analytic"] = json!({ "meshforge": am, "blender": ab });
        notes.push("analytic reference: the continuous terrain's normal under the texel (vertical projection; both bakers cast along the low normal, so neither is exact)".into());
        if verdict == "differs" && better {
            verdict = "within tolerance".into();
            notes.push("ours differs from Blender but is no farther from the analytic normal".into());
        }
    }
    Ok(json!({
        "name": name, "op": op, "status": "ok", "checked": checked_for(op),
        "summary": summary, "verdict": verdict, "notes": notes, "metrics": metrics,
    }))
}

fn pearson(a: &[f64], b: &[f64]) -> f64 {
    let n = a.len().max(1) as f64;
    let (ma, mb) = (a.iter().sum::<f64>() / n, b.iter().sum::<f64>() / n);
    let (mut sab, mut saa, mut sbb) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        sab += (x - ma) * (y - mb);
        saa += (x - ma) * (x - ma);
        sbb += (y - mb) * (y - mb);
    }
    sab / (saa * sbb).sqrt().max(1e-300)
}

/// scatter, hierarchy_move, gltf_tree_export: no single result mesh, so the
/// numbers both sides wrote in their results files are compared. The random
/// points differ by design (different generators): copy counts may differ
/// by 2 %, and a minimum distance must hold on our side.
fn scene_case(case: &Value, dir: &Path) -> Result<Value, String> {
    let name = case["name"].as_str().unwrap_or("?");
    let op = case["op"].as_str().unwrap_or("?");
    let extra = |file: &str| -> Option<Value> {
        let v: Value = serde_json::from_slice(&std::fs::read(dir.join(file)).ok()?).ok()?;
        let c = v["cases"].as_array()?.iter().find(|c| c["name"].as_str() == Some(name))?;
        c["extra"].is_object().then(|| c["extra"].clone())
    };
    let (Some(m), Some(b)) = (extra("meshforge.json"), extra("blender.json")) else {
        return Ok(json!({ "name": name, "op": op, "status": "missing", "error": "a side has no result" }));
    };
    let (mut ok, mut exact, mut parts) = (true, true, Vec::new());
    for key in ["instances", "result_faces", "objects", "nodes", "meshes", "roots"] {
        let (x, y) = (m[key].as_f64(), b[key].as_f64());
        let (x, y) = match (x, y) {
            (None, None) => continue,
            (Some(x), Some(y)) => (x, y),
            _ => return Err(format!("{name}: only one side has {key}")),
        };
        let tol = if matches!(key, "instances" | "result_faces") { 0.02 * y } else { 0.0 };
        ok &= (x - y).abs() <= tol;
        exact &= x == y;
        parts.push(format!("{key} {x} / {y}"));
    }
    if parts.is_empty() {
        return Err(format!("{name}: nothing to compare"));
    }
    // Where the last object ended up.
    let p = |v: &Value| v["last_at"].as_array().map(|a| a.iter().map(|x| x.as_f64().unwrap_or(f64::NAN)).collect::<Vec<_>>());
    match (p(&m), p(&b)) {
        (None, None) => {}
        (Some(x), Some(y)) if x.len() == 3 && y.len() == 3 => {
            let d = (0..3).map(|k| (x[k] - y[k]).powi(2)).sum::<f64>().sqrt();
            // f32 rounding on coordinates of a few hundred.
            ok &= d <= 1e-3;
            parts.push(format!("last object {d:.1e} apart"));
        }
        _ => return Err(format!("{name}: only one side has last_at")),
    }
    if let Some(r) = case["op_params"]["min_distance"].as_f64() {
        let (x, y) = (m["min_spacing"].as_f64().unwrap_or(0.0), b["min_spacing"].as_f64().unwrap_or(0.0));
        ok &= x >= r * 0.9999;
        exact = false;
        parts.push(format!("closest pair {x:.5} / {y:.5} (asked {r})"));
    }
    let verdict = match (ok, exact) {
        (false, _) => "differs",
        (true, true) => "match",
        _ => "within tolerance",
    };
    Ok(json!({
        "name": name, "op": op, "status": "ok", "checked": checked_for(op),
        "summary": format!("{} (ours / Blender)", parts.join(" · ")), "verdict": verdict,
        "notes": [if op == "scatter" { "counts only: the placement itself is random and is not compared" } else { "counts, and for a move the final position of the last object" }], "metrics": { "meshforge": m, "blender": b },
    }))
}

fn scalar_map_case(case: &Value, bdir: &Path, mdir: &Path) -> Result<Value, String> {
    let name = case["name"].as_str().unwrap_or("?");
    let op = case["op"].as_str().unwrap_or("?");
    let bp = bdir.join(format!("{name}.f32"));
    let mp = mdir.join(format!("{name}.f32"));
    for p in [&bp, &mp] {
        if !p.exists() {
            return Ok(json!({ "name": name, "op": op, "status": "missing",
                              "error": format!("{} not found", p.display()) }));
        }
    }
    let (b, m) = (load_raw(&bp)?, load_raw(&mp)?);
    if (b.w, b.h, b.c) != (m.w, m.h, m.c) || m.c != 1 {
        return Err(format!("{name}: image sizes or channels differ"));
    }
    let mask = inner_mask(&m);
    let idx: Vec<usize> = (0..m.w * m.h).filter(|&i| mask[i]).collect();
    let mv: Vec<f64> = idx.iter().map(|&i| m.data[i] as f64).collect();
    let bv: Vec<f64> = idx.iter().map(|&i| b.data[i] as f64).collect();
    let corr_mb = pearson(&mv, &bv);
    let mut metrics = json!({ "texels": idx.len(), "corr_meshforge_blender": r6(corr_mb) });
    let mut summary = format!("corr(ours, Blender) {corr_mb:.4}");
    let mut notes = vec!["mask: texels whose centre and 4 neighbours lie in a UV triangle".to_string()];
    let mut verdict = "unjudged (reported)".to_string();
    if case["quality"]["analytic_torus_curvature"].as_bool() == Some(true) {
        let p = &case["input"]["params"];
        let (big_r, r) = (p["major_radius"].as_f64().unwrap_or(1.0), p["minor_radius"].as_f64().unwrap_or(0.3));
        // Texel row y samples glTF v = (y + 0.5) / h = 1 - j/m: tube angle 2π (1 − v).
        let hv: Vec<f64> = idx
            .iter()
            .map(|&i| {
                let v = ((i / m.w) as f64 + 0.5) / m.h as f64;
                let a = std::f64::consts::TAU * (1.0 - v);
                (big_r + 2.0 * r * a.cos()) / (2.0 * r * (big_r + r * a.cos()))
            })
            .collect();
        let (cm, cb) = (pearson(&mv, &hv), pearson(&bv, &hv));
        metrics["corr_vs_analytic"] = json!({ "meshforge": r6(cm), "blender": r6(cb) });
        summary += &format!(" · corr vs analytic mean curvature {cm:.4} / {cb:.4} (ours / Blender)");
        verdict = if cm >= cb { "within tolerance" } else { "differs" }.to_string();
        notes.push("judged by correlation with the analytic mean curvature (Blender's Pointiness is not linear in curvature, so values are not compared directly)".into());
    }
    if let Some(n) = case["quality"]["note"].as_str() {
        notes.push(n.to_string());
    }
    Ok(json!({
        "name": name, "op": op, "status": "ok", "checked": checked_for(op),
        "summary": summary, "verdict": verdict, "notes": notes, "metrics": metrics,
    }))
}

// ---------------------------------------------------------------------------
// hair_fur: our shells and fins against Blender's strands
// ---------------------------------------------------------------------------

/// Our shells + fins (rebuilt from the input mesh and op_params, as the
/// timed run built them; textures alpha-tested with repeat) against the
/// strands Blender's Generate Hair Curves made on the same mesh: the
/// silhouette IoU says how well the cheap fur stands for real strands.
/// Reported, not judged (different output types).
fn hair_fur_case(case: &Value, bdir: &Path, mdir: &Path, root: &Path) -> Result<Value, String> {
    use meshforge::hair_cards::{fur, silhouette, StrandsRef};
    use meshforge_bench::curvefile::CurveFile;
    let name = case["name"].as_str().unwrap_or("?");
    let p = &case["op_params"];
    let inp = input(case, mdir, root)?;
    let m = mesh(&inp)?;
    let bpath = bdir.join(format!("{name}.mfhc"));
    if !bpath.exists() {
        return Ok(json!({ "name": name, "op": "hair_fur", "status": "missing",
                          "error": format!("{} not found", bpath.display()) }));
    }
    let c = CurveFile::read(&bpath)?.to_curves();
    // Blender's strands carry no radius: the op_params radius (root, tip).
    let r0 = p["strand_radius"].as_f64().unwrap_or(0.0001) as f32;
    let radius: Vec<[f32; 2]> = vec![[r0, r0 * 0.25]; c.len()];
    let s = StrandsRef { offsets: &c.offsets, positions: &c.positions, radius: &radius, root_normals: &[] };
    let o = meshforge_bench::fur::options(p);
    let sh = fur::shells(&m, &o).map_err(|e| e.to_string())?;
    let fi = fur::fins(&m, &o).map_err(|e| e.to_string())?;
    let ((shell, size, _), (fin, fw, fh)) = meshforge_bench::fur::textures(p);
    let mut layers: Vec<silhouette::AlphaLayer> = (0..sh.positions.len())
        .map(|k| silhouette::AlphaLayer {
            positions: &sh.positions[k],
            triangles: &sh.triangles,
            uvs: &sh.uvs,
            alpha: &shell,
            width: size,
            height: size,
            cutoff: sh.cutoffs[k],
            repeat: true,
        })
        .collect();
    let res = p["silhouette_res"].as_u64().unwrap_or(512) as u32;
    let shells_only = silhouette::compare_layers(&s, &layers, res);
    layers.push(silhouette::AlphaLayer {
        positions: &fi.positions,
        triangles: &fi.triangles,
        uvs: &fi.uvs,
        alpha: &fin,
        width: fw,
        height: fh,
        cutoff: 0.3,
        repeat: true,
    });
    let q = silhouette::compare_layers(&s, &layers, res);
    Ok(json!({
        "name": name, "op": "hair_fur", "status": "ok",
        "checked": checked_for("hair_fur"),
        "summary": format!("shells + fins vs Blender's {} strands: IoU {:.3}, coverage {:.3} (shells alone {:.3})", c.len(), q.mean_iou, q.mean_coverage, shells_only.mean_iou),
        "verdict": "reported (different output types)",
        "notes": ["ours: alpha-tested shell layers and fins (the hair_fur command's geometry and textures); Blender: Generate Hair Curves strands, drawn with op_params.strand_radius"],
        "metrics": {
            "strands": c.len(), "layers": o.layers,
            "iou": r6(q.mean_iou as f64), "coverage": r6(q.mean_coverage as f64), "iou_views": q.iou,
            "shells_only_iou": r6(shells_only.mean_iou as f64),
        },
    }))
}

// ---------------------------------------------------------------------------
// hair_cards_bake: the same cards textured with each side's baked alpha
// ---------------------------------------------------------------------------

/// The `strands_ball` strands and the finest card level (default options,
/// as both sides got them), textured with each side's baked coverage
/// (`<case>.f32`), against the strands: silhouette IoU and coverage at
/// two alpha cutoffs. Ours is judged no worse when its IoU at both
/// cutoffs is at least Blender's minus 0.005.
fn hair_cards_bake_case(case: &Value, bdir: &Path, mdir: &Path) -> Result<Value, String> {
    use meshforge::hair_cards::{bake::CardTextures, cards_from_strands, silhouette, synth, CardOptions, StrandsRef};
    let name = case["name"].as_str().unwrap_or("?");
    let ip = &case["input"]["params"];
    let geti = |k: &str| ip[k].as_u64().map(|v| v as usize).ok_or(format!("input.params.{k} missing"));
    let (curves, normals) = synth::clumped_ball(geti("strands")?, geti("points")?, geti("clumps")?);
    let s = StrandsRef {
        offsets: &curves.offsets,
        positions: &curves.positions,
        radius: &curves.width,
        root_normals: &normals,
    };
    let h = cards_from_strands(s, &CardOptions::default()).map_err(|e| e.to_string())?;
    let res = case["op_params"]["silhouette_res"].as_u64().unwrap_or(512) as u32;
    let cuts = [1.0f32 / 255.0, 0.3, 0.5];
    let mut sides = serde_json::Map::new();
    let mut parts = Vec::new();
    let mut ious: Vec<Vec<f32>> = Vec::new();
    for (side, dir) in [("meshforge", mdir), ("blender", bdir)] {
        let path = dir.join(format!("{name}.f32"));
        if !path.exists() {
            return Ok(json!({ "name": name, "op": "hair_cards_bake", "status": "missing",
                              "error": format!("{} not found", path.display()) }));
        }
        let r = load_raw(&path)?;
        if r.c != 1 {
            return Err(format!("{}: one channel (coverage) expected", path.display()));
        }
        let tex = CardTextures {
            width: r.w as u32,
            height: r.h as u32,
            alpha: r.data.iter().map(|&v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect(),
            ..Default::default()
        };
        let covered = tex.alpha.iter().filter(|&&a| a > 0).count() as f64 / tex.alpha.len().max(1) as f64;
        let mean = r.data.iter().map(|&v| v as f64).sum::<f64>() / r.data.len().max(1) as f64;
        let mut per = Vec::new();
        let mut iv = Vec::new();
        for &c in &cuts {
            let q = silhouette::compare_textured(&s, &h.lods[0], &tex, c, res);
            iv.push(q.mean_iou);
            per.push(json!({ "cutoff": c, "iou": r6(q.mean_iou as f64), "coverage": r6(q.mean_coverage as f64) }));
        }
        let op = silhouette::compare_opacity(&s, &h.lods[0], Some(&tex), res);
        parts.push(format!(
            "{side}: IoU {:.3} / {:.3} / {:.3} (cutoff 1/255 / 0.3 / 0.5), opacity MAE {:.3} (bias {:+.3}, reported)",
            iv[0], iv[1], iv[2], op.mean_mae, op.mean_bias
        ));
        ious.push(iv);
        sides.insert(side.into(), json!({ "size": [r.w, r.h], "covered_texels": r6(covered), "mean_alpha": r6(mean), "textured_lod0": per,
                                          "opacity": { "mae": r6(op.mean_mae as f64), "bias": r6(op.mean_bias as f64), "mae_per_view": op.mae.iter().map(|&v| r6(v as f64)).collect::<Vec<_>>() } }));
    }
    // Controls: the same cards fully opaque, and with a flat 50 % grey
    // alpha (what the coverage measure gives without any bake).
    let ctl = silhouette::compare(&s, &h.lods[0], res);
    let cop = silhouette::compare_opacity(&s, &h.lods[0], None, res);
    let (gw, gh) = (64u32, 32u32);
    let grey = CardTextures {
        width: gw,
        height: gh,
        alpha: vec![128; (gw * gh) as usize],
        ..Default::default()
    };
    let gop = silhouette::compare_opacity(&s, &h.lods[0], Some(&grey), res);
    let giou: Vec<f32> = cuts.iter().map(|&c| silhouette::compare_textured(&s, &h.lods[0], &grey, c, res).mean_iou).collect();
    parts.push(format!(
        "controls: opaque cards IoU {:.3}, MAE {:.3} (bias {:+.3}); flat 50 % alpha IoU {:.3} / {:.3} / {:.3}, MAE {:.3} (bias {:+.3})",
        ctl.mean_iou, cop.mean_mae, cop.mean_bias, giou[0], giou[1], giou[2], gop.mean_mae, gop.mean_bias
    ));
    sides.insert("opaque_control".into(), json!({ "iou": r6(ctl.mean_iou as f64), "coverage": r6(ctl.mean_coverage as f64),
                                                   "opacity": { "mae": r6(cop.mean_mae as f64), "bias": r6(cop.mean_bias as f64) } }));
    sides.insert("flat_grey_control".into(), json!({ "iou": giou.iter().map(|&v| r6(v as f64)).collect::<Vec<_>>(),
                                                      "opacity": { "mae": r6(gop.mean_mae as f64), "bias": r6(gop.mean_bias as f64) } }));
    // Judged: silhouette IoU only (ours no lower than Blender's - 0.005 at
    // every cutoff). Coverage MAE is reported, not judged: a flat grey
    // alpha scores well on it, so it cannot rank bakes yet.
    let ok = ious[0].iter().zip(&ious[1]).all(|(m, b)| *m >= b - 0.005);
    let verdict = if ok { "no worse on silhouette IoU" } else { "differs: worse on silhouette IoU" };
    Ok(json!({
        "name": name, "op": "hair_cards_bake", "status": "ok",
        "checked": checked_for("hair_cards_bake"),
        "summary": parts.join(" · "),
        "verdict": verdict,
        "notes": [
            "the same finest-level cards (shared atlas cells) textured with each side's coverage map; Blender: Cycles EMIT bake of the strands, selected to active".to_string(),
            "verdict against this row's own Blender output on silhouette IoU only (opaque cards score about as high, see the controls); coverage accuracy (opacity MAE vs the strands' fractional coverage, one pixel mask for every texture) is reported, not judged: a flat 50 % alpha scores well on it".to_string(),
            match case["op_params"]["supersample"].as_u64().unwrap_or(1) {
                1 => "Blender at 1x: one ray per texel centre (binary coverage, no anti-aliasing)".to_string(),
                s => format!("Blender supersampled {s}x per side ({} rays per texel, box-averaged)", s * s),
            },
            match case["op_params"]["blender_cards_per_cell"].as_u64() {
                None => "reference row, no speed claim: Blender bakes every card that shares an atlas cell into it in turn (not a careful-user setup)".to_string(),
                Some(k) => format!("careful-user row (speed claim): Blender's active object is {k} card(s) per atlas cell, the ones our bake uses (README Hair-card bake)"),
            },
            match case["op_params"]["blender_strands"].as_str().unwrap_or("all") {
                "near" => "Blender's tubes: the strands within reach of the active cards (culled untimed)".to_string(),
                "members" => "Blender's tubes: only the active cards' own strands".to_string(),
                _ => "Blender's tubes: every strand".to_string(),
            },
        ],
        "metrics": Value::Object(sides),
    }))
}

// ---------------------------------------------------------------------------
// hair_cards: both results against the strands they stand for
// ---------------------------------------------------------------------------

/// Silhouette of each side's mesh (our finest card level, Blender's ribbon
/// per strand) against the `strands_ball` strands, rebuilt here from the
/// case's input parameters. Different output types, so reported, not judged.
fn hair_cards_case(case: &Value, bdir: &Path, mdir: &Path) -> Result<Value, String> {
    use meshforge::hair_cards::{silhouette, synth, CardLod, StrandsRef};
    let name = case["name"].as_str().unwrap_or("?");
    let ip = &case["input"]["params"];
    let geti = |k: &str| ip[k].as_u64().map(|v| v as usize).ok_or(format!("input.params.{k} missing"));
    let (curves, normals) = synth::clumped_ball(geti("strands")?, geti("points")?, geti("clumps")?);
    let s = StrandsRef {
        offsets: &curves.offsets,
        positions: &curves.positions,
        radius: &curves.width,
        root_normals: &normals,
    };
    let res = case["op_params"]["silhouette_res"].as_u64().unwrap_or(512) as u32;
    let mut sides = serde_json::Map::new();
    let mut parts = Vec::new();
    for (side, dir) in [("meshforge", mdir), ("blender", bdir)] {
        let path = dir.join(format!("{name}.mfbq"));
        if !path.exists() {
            return Ok(json!({ "name": name, "op": "hair_cards", "status": "missing",
                              "error": format!("{} not found", path.display()) }));
        }
        let f = load(&path)?;
        let mut lod = CardLod { positions: f.pos.clone(), ..Default::default() };
        let mut at = 0usize;
        for &n in &f.sizes {
            let c = &f.corners[at..at + n as usize];
            for k in 1..c.len().saturating_sub(1) {
                lod.triangles.push([c[0], c[k], c[k + 1]]);
            }
            at += n as usize;
        }
        let q = silhouette::compare(&s, &lod, res);
        parts.push(format!("{side}: {} tris, IoU {:.3}, coverage {:.3}", lod.triangles.len(), q.mean_iou, q.mean_coverage));
        sides.insert(
            side.into(),
            json!({ "triangles": lod.triangles.len(), "iou": q.mean_iou, "coverage": q.mean_coverage, "iou_views": q.iou }),
        );
    }
    Ok(json!({
        "name": name, "op": "hair_cards", "status": "ok",
        "checked": checked_for("hair_cards"),
        "summary": parts.join(" · "),
        "verdict": "reported (different output types)",
        "notes": ["ours: finest card level (opaque, no alpha); Blender: one ribbon per strand"],
        "metrics": Value::Object(sides),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `.f32` dump: `w x h`, 3 channels all equal to `f(x, y)`, every texel baked.
    fn put_raw(p: &Path, w: usize, h: usize, f: impl Fn(usize, usize) -> f32) {
        let mut b = Vec::new();
        for v in [w as u32, h as u32, 3] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        for y in 0..h {
            for x in 0..w {
                for _ in 0..3 {
                    b.extend_from_slice(&f(x, y).to_le_bytes());
                }
            }
        }
        b.extend(std::iter::repeat_n(meshforge::bake::MASK_BAKED, w * h));
        std::fs::write(p, b).unwrap();
    }

    #[test]
    fn clamped_rows_keep_hot_texels_and_zeros_in_full_range() {
        let t = std::env::temp_dir().join(format!("bq-clamp-{}", std::process::id()));
        let (bd, md) = (t.join("blender"), t.join("meshforge"));
        std::fs::create_dir_all(&bd).unwrap();
        std::fs::create_dir_all(&md).unwrap();
        // 8 x 8: interior texels are the inner 6 x 6 (36). Blender: 0.5
        // everywhere, one hot texel of 400 and one black texel. Ours: 0.5
        // everywhere, the hot texel at 200 and the black one lit.
        let hot = |x, y| (x, y) == (3, 3);
        let dark = |x, y| (x, y) == (4, 4);
        let corner = |x, y| (x, y) == (0, 0);
        put_raw(&bd.join("c.f32"), 8, 8, |x, y| if hot(x, y) { 400.0 } else if dark(x, y) { 0.0 } else if corner(x, y) { 2.5 } else { 0.5 });
        put_raw(&md.join("c.f32"), 8, 8, |x, y| if hot(x, y) { 200.0 } else { 0.5 });
        let case = json!({ "name": "c", "op": "bake_lightmap", "quality": { "clamp": 1.0 } });
        let r = bake_case(&case, &bd, &md, &t).unwrap();
        let m = &r["metrics"];
        assert_eq!(m["texels"], json!(36));
        // Clamped: the hot texel reads 1 on both sides; only the dark texel differs (0.5).
        let want = 10.0 * (36.0f64 / 0.25).log10();
        assert!((m["meshforge_vs_blender"]["psnr_db"].as_f64().unwrap() - want).abs() < 1e-3, "{m}");
        // Full range keeps both: ours' mean (200 + 35 x 0.5) over Blender's (400 + 34 x 0.5).
        let rel = m["full_range"]["meshforge_vs_blender"]["rel_mean_error"].as_array().unwrap().clone();
        assert_eq!(rel.len(), 3);
        let want = (200.0 + 35.0 * 0.5) / (400.0 + 34.0 * 0.5) - 1.0;
        for v in rel {
            assert!((v.as_f64().unwrap() - want).abs() < 1e-5, "{m}");
        }
        assert!((m["full_range"]["meshforge_vs_blender"]["zero_mismatch"].as_f64().unwrap() - 1.0 / 36.0).abs() < 1e-5);
        // The 28 border texels (outer ring): ours 0.5, Blender 0.5 but
        // (0, 0) at 2.5, so ours is 14 / 16 - 1 = -12.5 % there.
        assert_eq!(m["full_range"]["meshforge_vs_blender"]["border_texels"], json!(28));
        assert!((m["full_range"]["meshforge_vs_blender"]["border_mean_error"].as_f64().unwrap() + 0.125).abs() < 1e-5, "{m}");
        assert!(r["summary"].as_str().unwrap().contains("one side 0 on 2.78% of texels; border texels mean error -12.5%"), "{}", r["summary"]);
        // Without clamp: no full_range block, and the hot texel dominates.
        let plain = bake_case(&json!({ "name": "c", "op": "bake_lightmap" }), &bd, &md, &t).unwrap();
        assert!(plain["metrics"]["full_range"].is_null());
        assert!(plain["metrics"]["meshforge_vs_blender"]["psnr_db"].as_f64().unwrap() < 0.0);
        std::fs::remove_dir_all(&t).ok();
    }

    #[test]
    fn ref_file_prefers_the_run_then_the_refs_dir() {
        let t = std::env::temp_dir().join(format!("bq-ref-{}", std::process::id()));
        let run = t.join("run/meshes/blender");
        let refs = t.join("refs");
        std::fs::create_dir_all(&run).unwrap();
        std::fs::create_dir_all(refs.join("blender")).unwrap();
        // Missing everywhere: the run path, source "run".
        assert_eq!(ref_file_in(&run, "blender", "r", None), (run.join("r.f32"), "run"));
        assert_eq!(ref_file_in(&run, "blender", "r", Some(&refs)), (refs.join("blender/r.f32"), "env"));
        // In the refs dir only.
        std::fs::write(refs.join("blender/r.f32"), b"x").unwrap();
        assert_eq!(ref_file_in(&run, "blender", "r", Some(&refs)), (refs.join("blender/r.f32"), "env"));
        // In the run too: the run wins.
        std::fs::write(run.join("r.f32"), b"x").unwrap();
        assert_eq!(ref_file_in(&run, "blender", "r", Some(&refs)), (run.join("r.f32"), "run"));
        assert_eq!(ref_file_in(&run, "blender", "r", None), (run.join("r.f32"), "run"));
        std::fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn missing_ref_note_names_the_file_and_never_falls_back() {
        let n = missing_ref_note("bake_lightmap_room_1k_ref16k", Path::new("/x/blender/bake_lightmap_room_1k_ref16k.f32"), false);
        assert!(n.contains("/x/blender/bake_lightmap_room_1k_ref16k.f32"), "{n}");
        assert!(n.contains("not judged") && n.contains("MESHFORGE_BENCH_REFS not set") && n.contains("refs/README.md"), "{n}");
        assert!(!missing_ref_note("r", Path::new("/y"), true).contains("not set"));
    }

    #[test]
    fn ref_check_flags_a_sha_that_differs_from_the_sums() {
        let t = std::env::temp_dir().join(format!("bq-sum-{}", std::process::id()));
        std::fs::create_dir_all(&t).unwrap();
        let f = t.join("r.f32");
        std::fs::write(&f, b"abc").unwrap();
        let good = meshforge_bench::sha256::hex(b"abc");
        let mut sums = std::collections::HashMap::new();
        sums.insert("blender/r.f32".to_string(), good.clone());
        assert_eq!(ref_check(&f, "env", "blender", "r", &sums)["matches"], json!(true));
        sums.insert("blender/r.f32".to_string(), "00".repeat(32));
        let c = ref_check(&f, "env", "blender", "r", &sums);
        assert_eq!(c["matches"], json!(false));
        assert_eq!(c["sha256"], json!(good));
        assert_eq!(ref_check(&f, "run", "meshforge", "r", &sums)["matches"], Value::Null);
        std::fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn listed_ref_sums_reads_the_committed_file() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let sums = listed_ref_sums(&root).unwrap();
        assert_eq!(sums.len(), 12, "{sums:?}");
        assert!(sums.contains_key("blender/bake_lightmap_room_1k_ref16k.f32"));
        assert!(sums.contains_key("meshforge/bake_lightmap_classroom_1k_ref16k.f32"));
        // The AO references hosted on the bench-refs-ao-1 release (refs/fetch.sh).
        for k in ["bake_ao_terrain_1k_ref", "bake_ao_terrain_2k_ref"] {
            for s in ["blender", "meshforge"] {
                assert!(sums.contains_key(&format!("{s}/{k}.f32")), "{s}/{k}.f32");
            }
        }
        // Outside the repo: an error naming the file, not an empty map.
        let e = listed_ref_sums(Path::new("/nonexistent-root")).unwrap_err();
        assert!(e.contains("/nonexistent-root/bench-blender/refs/SHA256SUMS"), "{e}");
    }

    /// Two unit-ish quads sharing no edge: overlapping in UV they count,
    /// side by side they do not; one quad folded onto itself does not.
    #[test]
    fn island_overlap_counts_only_different_islands() {
        let quad = |uv: [[f32; 2]; 4], base: u32| (vec![base, base + 1, base + 2, base + 3], uv);
        let sq = |x: f32, y: f32, s: f32| [[x, y], [x + s, y], [x + s, y - s], [x, y - s]];
        let file = |quads: Vec<(Vec<u32>, [[f32; 2]; 4])>| MeshFile {
            pos: Vec::new(),
            sizes: vec![4; quads.len()],
            corners: quads.iter().flat_map(|q| q.0.clone()).collect(),
            normals: None,
            uvs: Some(quads.iter().flat_map(|q| q.1).collect()),
            no_positions: true,
            corner_normals: None,
        };
        // Stored v down: v = 1 - y.
        let apart = file(vec![
            quad(sq(0.1, 0.9, 0.3), 0),
            quad(sq(0.6, 0.9, 0.3), 4),
        ]);
        assert_eq!(island_overlap(&apart, 64).0, 0);
        let stacked = file(vec![
            quad(sq(0.1, 0.9, 0.3), 0),
            quad(sq(0.2, 0.8, 0.3), 4),
        ]);
        let (o, c) = island_overlap(&stacked, 64);
        assert!(o > 0 && o < c, "{o} of {c}");
        // One island of two faces (shared edge, same UVs) folded: the
        // second face mirrored over the first. No overlap between islands.
        let folded = MeshFile {
            pos: Vec::new(),
            sizes: vec![3, 3],
            corners: vec![0, 1, 2, 1, 0, 3],
            normals: None,
            uvs: Some(vec![
                [0.1, 0.9],
                [0.5, 0.9],
                [0.3, 0.5],
                [0.5, 0.9],
                [0.1, 0.9],
                [0.3, 0.6],
            ]),
            no_positions: true,
            corner_normals: None,
        };
        assert_eq!(island_overlap(&folded, 64).0, 0);
    }
}
