//! Input files and fetched data the selected cases read (bench-blender/README.md
//! "Input files"). A fresh clone needs nothing prepared by hand:
//!
//! - **Written inputs** (`weights_body`, `pbr_glb`, `anim_glb`, the hair-card
//!   rows' GLB and strands): generated from code and committed CC0 data,
//!   deterministically. With `$MESHFORGE_BENCH_INPUTS` set (bench_lib.sh sets
//!   it and writes them first with `--write-inputs`), a missing file is written
//!   there and existing files are left alone. Without it they go to
//!   `<repo>/.cache/bench-inputs/<build>/`, one folder per build of this binary
//!   (path, size and modification time), so a rebuilt generator never reads a
//!   stale file and two builds run side by side never overwrite each other.
//! - **`param_set`** (UV parity rows): the 20 parts of the parameterization
//!   benchmark listed in `bench-blender/param_subset.json` (CC0 and CC-BY 4.0,
//!   so never committed). When a file is missing or its sha256 differs,
//!   `bench-blender/fetch_param_subset.py` fetches it (sha256-pinned).
//!
//! Any failure is an error before the first case runs: the bench exits
//! non-zero and says which input is missing and why. Untimed.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The environment variable naming the input directory.
pub const ENV: &str = "MESHFORGE_BENCH_INPUTS";

static DIR: OnceLock<PathBuf> = OnceLock::new();

/// The directory the written inputs are read from: the one [`ensure`]
/// prepared, else `$MESHFORGE_BENCH_INPUTS`.
pub fn dir() -> Result<PathBuf, String> {
    if let Some(d) = DIR.get() {
        return Ok(d.clone());
    }
    match std::env::var_os(ENV) {
        Some(d) if !d.is_empty() => Ok(d.into()),
        _ => Err(format!(
            "{ENV} is not set and no input directory was prepared \
             (meshforge-bench writes missing inputs itself before the cases run)"
        )),
    }
}

/// The prepared directory, if [`ensure`] picked one (passed on to the
/// memory-pass children).
pub fn prepared() -> Option<&'static Path> {
    DIR.get().map(PathBuf::as_path)
}

fn generator(c: &Value) -> Option<&str> {
    c["input"]["generator"].as_str()
}

/// Does this case read a file that [`write`] makes?
pub fn needs_file(c: &Value) -> bool {
    matches!(generator(c), Some("weights_body" | "pbr_glb" | "anim_glb"))
        || c["op"].as_str() == Some("hair_cards_bake")
}

/// Writes the input files of `selected` into `out`, skipping a file when
/// `skip(name)` says so. Prints one `INPUT` line per file written.
pub fn write(
    selected: &[&Value],
    out: &Path,
    root: &Path,
    skip: &dyn Fn(&str) -> bool,
) -> Result<(), String> {
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut weights_written = std::collections::BTreeSet::new();
    for c in selected {
        let name = c["name"].as_str().unwrap_or("?");
        if generator(c) == Some("weights_body") {
            let p = &c["input"]["params"];
            let file = crate::rig_weights::input_name(p);
            if !skip(&file) && weights_written.insert(file) {
                let f = crate::rig_weights::write_input(root, out, p)
                    .map_err(|e| format!("{name}: {e}"))?;
                println!("INPUT {f}");
            }
            continue;
        }
        let glb = format!("{name}.glb");
        let is_cards = c["op"].as_str() == Some("hair_cards_bake");
        if !(is_cards || matches!(generator(c), Some("pbr_glb" | "anim_glb"))) || skip(&glb) {
            continue;
        }
        if is_cards {
            if let Some(b) =
                crate::hair_cards::input_strands(c).map_err(|e| format!("{name}: {e}"))?
            {
                let path = out.join(format!("{name}.strands"));
                std::fs::write(&path, &b).map_err(|e| format!("{}: {e}", path.display()))?;
                println!("INPUT {name}.strands {} strands", b.len() / 4);
            }
        }
        let made = if is_cards {
            crate::hair_cards::input_glb(c)
        } else if generator(c) == Some("pbr_glb") {
            meshforge_bench::pbr::pbr_glb(&c["input"]["params"])
        } else {
            crate::anim::anim_glb(&c["input"]["params"])
        };
        let b = made.map_err(|e| format!("{name}: {e}"))?;
        let path = out.join(&glb);
        std::fs::write(&path, &b).map_err(|e| format!("{}: {e}", path.display()))?;
        println!(
            "INPUT {name} {} bytes sha256 {}",
            b.len(),
            meshforge_bench::sha256::hex(&b)
        );
    }
    Ok(())
}

/// This build of the binary: FNV-1a over its path, size and modification
/// time (one cache folder per build).
fn build_key() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let exe = exe.canonicalize().unwrap_or(exe);
    let md = std::fs::metadata(&exe).map_err(|e| format!("{}: {e}", exe.display()))?;
    let mtime = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let key = format!(
        "{}|{}|{}|{}",
        exe.display(),
        md.len(),
        mtime,
        env!("CARGO_PKG_VERSION")
    );
    for b in key.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    Ok(format!("{h:016x}"))
}

/// Fetches the `param_set` subset when a listed file is missing or wrong.
fn ensure_param_set(selected: &[&Value], root: &Path) -> Result<(), String> {
    let manifests: std::collections::BTreeSet<&str> = selected
        .iter()
        .filter(|c| generator(c) == Some("param_set"))
        .filter_map(|c| c["input"]["params"]["manifest"].as_str())
        .collect();
    if manifests.is_empty() {
        return Ok(());
    }
    let dir = crate::uvparity::param_dir(root);
    let complete = || -> Result<bool, String> {
        for m in &manifests {
            let path = root.join(m);
            let man: Value = serde_json::from_str(
                &std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?,
            )
            .map_err(|e| format!("{}: {e}", path.display()))?;
            for f in man["files"]
                .as_array()
                .ok_or(format!("{m}: files missing"))?
            {
                let member = f["member"].as_str().unwrap_or("");
                let file = dir.join(member.rsplit('/').next().unwrap_or(member));
                let ok = std::fs::read(&file).is_ok_and(|b| {
                    Some(meshforge_bench::sha256::hex(&b).as_str()) == f["sha256"].as_str()
                });
                if !ok {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    };
    if complete()? {
        return Ok(());
    }
    let script = root.join("bench-blender").join("fetch_param_subset.py");
    eprintln!(
        "param_set: fetching the parameterization subset into {} (untimed)",
        dir.display()
    );
    let st = std::process::Command::new("python3")
        .arg("-I")
        .arg(&script)
        .arg("--dir")
        .arg(&dir)
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit())
        .status()
        .map_err(|e| format!("param_set: could not run python3 {}: {e}", script.display()))?;
    if !st.success() {
        return Err(format!(
            "param_set: {} failed ({st}); the UV parity rows need the files listed in {}",
            script.display(),
            manifests.iter().copied().collect::<Vec<_>>().join(", ")
        ));
    }
    if !complete()? {
        return Err(format!(
            "param_set: files in {} still missing or not matching their sha256 after the fetch",
            dir.display()
        ));
    }
    Ok(())
}

/// Makes every input the selected cases read, before any case runs (see the
/// module docs). Returns the input directory when a case reads one.
pub fn ensure(selected: &[&Value], root: &Path) -> Result<Option<PathBuf>, String> {
    ensure_param_set(selected, root)?;
    if !selected.iter().any(|c| needs_file(c)) {
        return Ok(None);
    }
    let dir = match std::env::var_os(ENV) {
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => root.join(".cache").join("bench-inputs").join(build_key()?),
    };
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    // Written into a private staging folder, then renamed into place, so a
    // reader never sees a half-written file.
    let stage = dir.join(format!(".staging-{}", std::process::id()));
    let res = write(selected, &stage, root, &|name| dir.join(name).exists()).and_then(|()| {
        for e in std::fs::read_dir(&stage).map_err(|e| format!("{}: {e}", stage.display()))? {
            let e = e.map_err(|e| e.to_string())?;
            let to = dir.join(e.file_name());
            std::fs::rename(e.path(), &to).map_err(|e| format!("{}: {e}", to.display()))?;
        }
        Ok(())
    });
    let _ = std::fs::remove_dir_all(&stage);
    res?;
    let _ = DIR.set(dir.clone());
    Ok(Some(dir))
}
