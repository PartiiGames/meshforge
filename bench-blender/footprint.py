#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Footprint: meshforge vs Blender on the same machine (sizes and max RSS).

Run through bench-blender/footprint.sh, which finds the inputs. Blender is run
as an external program only (headless, factory settings).

Measures:
  * installed size: CLI binary, CLI release archive, wasm files (raw, gzip -9,
    brotli if the `brotli` tool or module exists), Blender's extracted folder and
    its tarball;
  * max RSS (GNU /usr/bin/time %M; its own floor, `/bin/true`, is recorded):
    idle start-up (`meshforge --version` vs `blender -b --factory-startup` with
    `import bpy`) and one small job, the same on both sides: a cube, bevel every
    edge (3 segments, width 0.1), write a .glb. Median of N runs.

Writes <out>/footprint.json and <out>/footprint.md. Exits non-zero if any run
fails or a required input is missing.
"""
import gzip
import json
import os
import shutil
import statistics
import subprocess
import sys
import tempfile

BLENDER_IDLE = "import bpy\n"
BLENDER_JOB = r"""
import bpy, sys
out = sys.argv[sys.argv.index("--") + 1]
bpy.ops.wm.read_factory_settings(use_empty=True)
bpy.ops.mesh.primitive_cube_add(size=1.0)
ob = bpy.context.active_object
m = ob.modifiers.new("bevel", "BEVEL")
m.width = 0.1
m.segments = 3
m.limit_method = "NONE"
bpy.ops.object.modifier_apply(modifier=m.name)
bpy.ops.export_scene.gltf(filepath=out, export_format="GLB")
"""
MESHFORGE_JOB = (
    '[{"op":"create_primitive","kind":"cube","name":"c"},'
    '{"op":"bevel","object":"c","select":{"sharper_than_deg":30},"width":0.1,"segments":3}]'
)


def die(msg):
    print(f"footprint: FAILED {msg}", file=sys.stderr)
    sys.exit(1)


def dir_size(path):
    total = 0
    for root, _dirs, files in os.walk(path):
        for f in files:
            p = os.path.join(root, f)
            if not os.path.islink(p):
                total += os.path.getsize(p)
    return total


def brotli_size(data):
    try:
        import brotli  # type: ignore

        return len(brotli.compress(data, quality=11))
    except ImportError:
        pass
    tool = shutil.which("brotli")
    if not tool:
        return None
    r = subprocess.run([tool, "-c", "-q", "11", "-"], input=data, capture_output=True)
    return len(r.stdout) if r.returncode == 0 else None


TIME = "/usr/bin/time"


def max_rss_kib(cmd, check_file=None):
    """Runs cmd under GNU time; returns its max RSS in KiB (%M).

    A small C launcher is needed: Linux keeps the parent's RSS high-water mark
    across fork/vfork + exec, so wait4() from Python would report Python's own
    ~14 MB as the floor. GNU time's floor (`/bin/true`) is recorded as
    `launcher_floor`.
    """
    if check_file and os.path.exists(check_file):
        os.remove(check_file)
    fd, rss_file = tempfile.mkstemp(prefix="footprint-rss-")
    os.close(fd)
    p = subprocess.run([TIME, "-o", rss_file, "-f", "%M"] + cmd,
                       stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    text = open(rss_file).read().strip().splitlines()
    os.remove(rss_file)
    if p.returncode != 0:
        die(f"{cmd[0]} exited {p.returncode}: {p.stderr.decode(errors='replace')[-800:]}")
    if check_file and (not os.path.exists(check_file) or os.path.getsize(check_file) == 0):
        die(f"{cmd[0]} did not write {check_file}")
    return int(text[-1])


def median_rss(cmd, runs, check_file=None):
    vals = [max_rss_kib(cmd, check_file) for _ in range(runs)]
    return {"runs_kib": vals, "median_kib": int(statistics.median(vals))}


def ratio(a, b):
    return round(a / b, 1) if a and b else None


def mib(n):
    return f"{n / (1 << 20):.2f} MB" if n is not None else "n/a"


def main():
    import argparse

    ap = argparse.ArgumentParser()
    ap.add_argument("--meshforge", required=True)
    ap.add_argument("--archive")
    ap.add_argument("--wasm", action="append", default=[])
    ap.add_argument("--blender-dir", required=True)
    ap.add_argument("--blender-tarball")
    ap.add_argument("--runs", type=int, default=3)
    ap.add_argument("--out", required=True)
    a = ap.parse_args()

    if not os.access(TIME, os.X_OK):
        die(f"{TIME} (GNU time) is missing: apt-get install time")
    blender = os.path.join(a.blender_dir, "blender")
    for p in (a.meshforge, blender):
        if not os.access(p, os.X_OK):
            die(f"not executable: {p}")
    os.makedirs(a.out, exist_ok=True)
    work = tempfile.mkdtemp(prefix="footprint-")

    res = {"schema": "meshforge-footprint/1", "runs": a.runs}
    res["machine"] = {
        "uname": " ".join(os.uname()),
        "nproc": os.cpu_count(),
        "load_start": open("/proc/loadavg").read().split()[:3],
    }
    ver = subprocess.run([a.meshforge, "--version"], capture_output=True, text=True).stdout.strip()
    bver = subprocess.run([blender, "--version"], capture_output=True, text=True).stdout.splitlines()
    res["versions"] = {"meshforge": ver, "blender": bver[0] if bver else None}

    # ---- sizes
    size = {"meshforge_cli_bytes": os.path.getsize(a.meshforge)}
    if a.archive:
        size["meshforge_archive_bytes"] = os.path.getsize(a.archive)
        size["meshforge_archive"] = os.path.basename(a.archive)
    wasm = []
    for w in a.wasm:
        data = open(w, "rb").read()
        wasm.append({
            "file": os.path.basename(w),
            "raw_bytes": len(data),
            "gzip_bytes": len(gzip.compress(data, 9, mtime=0)),
            "brotli_bytes": brotli_size(data),
        })
    size["wasm"] = wasm
    size["blender_installed_bytes"] = dir_size(a.blender_dir)
    if a.blender_tarball and os.path.exists(a.blender_tarball):
        size["blender_tarball_bytes"] = os.path.getsize(a.blender_tarball)
    else:
        size["blender_tarball_bytes"] = None
    res["size"] = size

    # ---- memory
    idle_py = os.path.join(work, "idle.py")
    job_py = os.path.join(work, "job.py")
    open(idle_py, "w").write(BLENDER_IDLE)
    open(job_py, "w").write(BLENDER_JOB)
    mf_glb = os.path.join(work, "mf.glb")
    bl_glb = os.path.join(work, "bl.glb")
    bl = [blender, "-b", "--factory-startup", "-noaudio", "--python-exit-code", "1"]
    mem = {
        "launcher_floor": median_rss(["/bin/true"], a.runs),
        "meshforge_idle": median_rss([a.meshforge, "--version"], a.runs),
        "blender_idle": median_rss(bl + ["-P", idle_py], a.runs),
        "meshforge_job": median_rss(
            [a.meshforge, "apply", "-e", MESHFORGE_JOB, "-o", mf_glb], a.runs, mf_glb),
        "blender_job": median_rss(bl + ["-P", job_py, "--", bl_glb], a.runs, bl_glb),
    }
    mem["job"] = "cube, bevel all 12 edges (3 segments, width 0.1), write .glb"
    res["max_rss"] = mem
    res["machine"]["load_end"] = open("/proc/loadavg").read().split()[:3]
    shutil.rmtree(work, ignore_errors=True)

    # ---- ratios (Blender / meshforge: higher is better for meshforge)
    r = {
        "installed": ratio(size["blender_installed_bytes"], size["meshforge_cli_bytes"]),
        "download": ratio(size["blender_tarball_bytes"], size.get("meshforge_archive_bytes")),
        "idle_rss": ratio(mem["blender_idle"]["median_kib"], mem["meshforge_idle"]["median_kib"]),
        "job_rss": ratio(mem["blender_job"]["median_kib"], mem["meshforge_job"]["median_kib"]),
    }
    if wasm:
        r["installed_vs_wasm_gzip"] = ratio(size["blender_installed_bytes"],
                                            sum(w["gzip_bytes"] for w in wasm))
    res["ratio_blender_over_meshforge"] = r

    with open(os.path.join(a.out, "footprint.json"), "w") as f:
        json.dump(res, f, indent=2)

    kib = lambda k: f"{k / 1024:.1f} MB"
    md = [
        f"### Footprint: {ver} vs {res['versions']['blender']} ({os.uname().machine}, "
        f"median of {a.runs} runs)",
        "",
        "| what | meshforge | Blender | Blender / meshforge |",
        "|---|---:|---:|---:|",
        f"| installed (CLI binary vs extracted folder) | {mib(size['meshforge_cli_bytes'])} | "
        f"{mib(size['blender_installed_bytes'])} | {r['installed']}x |",
        f"| download (release archive vs tarball) | {mib(size.get('meshforge_archive_bytes'))} | "
        f"{mib(size['blender_tarball_bytes'])} | {r['download'] or 'n/a'}x |",
    ]
    for w in wasm:
        br = mib(w["brotli_bytes"]) if w["brotli_bytes"] else "n/a"
        md.append(f"| wasm {w['file']} (raw / gzip / brotli) | {mib(w['raw_bytes'])} / "
                  f"{mib(w['gzip_bytes'])} / {br} | | |")
    md += [
        f"| max RSS, idle start-up | {kib(mem['meshforge_idle']['median_kib'])} | "
        f"{kib(mem['blender_idle']['median_kib'])} | {r['idle_rss']}x |",
        f"| max RSS, small job ({mem['job']}) | {kib(mem['meshforge_job']['median_kib'])} | "
        f"{kib(mem['blender_job']['median_kib'])} | {r['job_rss']}x |",
        "",
        f"MB = MiB. Max RSS by GNU time (`%M`); its floor (`/bin/true`) is "
        f"{kib(mem['launcher_floor']['median_kib'])}. "
        f"Load: start {' '.join(res['machine']['load_start'])}, "
        f"end {' '.join(res['machine']['load_end'])}. Machine: {res['machine']['uname']}.",
    ]
    open(os.path.join(a.out, "footprint.md"), "w").write("\n".join(md) + "\n")
    print("\n".join(md))


if __name__ == "__main__":
    main()
