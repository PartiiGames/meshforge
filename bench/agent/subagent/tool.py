#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""The one command a benchmark subagent uses. Same shape for both surfaces.

  tool.py --run RUN_DIR call            < step input (JSON commands | Python script)
  tool.py --run RUN_DIR export --out FILE.glb
  tool.py --run RUN_DIR ops [OP] [--text]   (meshforge only: `meshforge ops`, counts as a call)
  tool.py --run RUN_DIR weights              (meshforge only: `meshforge weights` against the start
                                              file's skeleton, result loaded back; counts as a call)
  tool.py init ... [--start START.glb]       preload the task's starting model on either surface
  tool.py init --run RUN_DIR --surface meshforge|blender --task ID --seed N [--exec local|farm]
          [--meshforge-bin PATH] [--blender-bin PATH] [--farm-cache NAME] [--max-calls 12]

RUN_DIR/run.json fixes the surface and limits; calls are logged to RUN_DIR/calls.jsonl.
`call` refuses once max_calls calls were made; `export` is always allowed and writes a
receipt (sha256 of the GLB) that collect.py checks, so only this tool's export counts.
"""
import argparse
import datetime as dt
import fcntl
import hashlib
import json
import os
import sys
import time

AGENT_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, AGENT_DIR)

from agentbench import geom, glb as glbmod  # noqa: E402
from agentbench.surfaces import BlenderSurface, FarmBlenderSurface, MeshforgeSurface  # noqa: E402


def now():
    return dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds")


def surface_for(cfg, run_dir):
    if cfg["surface"] == "meshforge":
        s = MeshforgeSurface(cfg["meshforge_bin"])
    elif cfg["exec"] == "farm":
        s = FarmBlenderSurface(cfg["farm_cache"], cfg["run_key"], cfg.get("blender_version", "5.0.1"))
    else:
        s = BlenderSurface(cfg["blender_bin"])
    s.reset(os.path.join(run_dir, "state"))
    return s


def cmd_init(a):
    os.makedirs(a.run, exist_ok=True)
    if os.path.exists(os.path.join(a.run, "run.json")) and not a.force:
        sys.exit(f"{a.run} already initialised (use --force to overwrite run.json)")
    for stale in ("calls.jsonl", "receipts.jsonl", "receipt.json"):   # --force starts the run over
        if os.path.exists(os.path.join(a.run, stale)):
            os.remove(os.path.join(a.run, stale))
    cfg = {"surface": a.surface, "task": a.task, "seed": a.seed, "max_calls": a.max_calls, "max_chars": a.max_chars,
           "exec": "local" if a.surface == "meshforge" else a.exec,
           "meshforge_bin": os.path.abspath(a.meshforge_bin) if a.meshforge_bin else None,
           "blender_bin": os.path.abspath(a.blender_bin) if a.blender_bin else None,
           "farm_cache": a.farm_cache, "run_key": f"{os.path.basename(os.path.abspath(a.run))}-{int(time.time())}",
           "blender_version": a.blender_version, "created": now(),
           "start": os.path.abspath(a.start) if a.start else None,
           "start_sha256": hashlib.sha256(open(a.start, "rb").read()).hexdigest() if a.start else None}
    if a.surface == "meshforge" and not cfg["meshforge_bin"]:
        sys.exit("--meshforge-bin is required for the meshforge surface")
    if a.surface == "blender" and cfg["exec"] == "local" and not cfg["blender_bin"]:
        sys.exit("--blender-bin is required for --exec local")
    if cfg["start"]:
        preload(cfg, a.run)
    with open(os.path.join(a.run, "run.json"), "w") as f:
        json.dump(cfg, f, indent=1)
    print(json.dumps(cfg))


def _mesh_node_names(path):
    import struct
    data = open(path, "rb").read()
    js = json.loads(data[20:20 + struct.unpack_from("<I", data, 12)[0]])
    return [n.get("name") for n in js.get("nodes", []) if "mesh" in n]


def _meshforge_in(cfg, path):
    """`--in` for a file: a single-mesh file is named after its node (the CLI would use the file stem)."""
    names = _mesh_node_names(path)
    return f"{names[0]}={path}" if len(names) == 1 and names[0] else path


def preload(cfg, run_dir):
    """Loads the starting model into the run's first state, the same file on both surfaces."""
    import subprocess
    import shutil
    state = os.path.join(run_dir, "state")
    shutil.rmtree(state, ignore_errors=True)   # a fresh first state, also on --force
    os.makedirs(state)
    if cfg["surface"] == "meshforge":
        p = subprocess.run([cfg["meshforge_bin"], "apply", "--in", _meshforge_in(cfg, cfg["start"]), "--session",
                            os.path.join(state, "session.mfs"), "-e", "[]"], text=True, capture_output=True, timeout=120)
    else:
        if cfg["exec"] != "local":
            sys.exit("--start needs --exec local for Blender")
        p = subprocess.run([cfg["blender_bin"], "-b", "--factory-startup", "--python-exit-code", "1", "--python",
                            os.path.join(AGENT_DIR, "blender", "import_start.py"), "--", cfg["start"],
                            os.path.join(state, "scene.blend")], text=True, capture_output=True, timeout=300)
    if p.returncode != 0:
        sys.exit(f"preload failed: {(p.stdout + p.stderr)[-1500:]}")


def cmd_ops(a, cfg, log):
    """meshforge's own discovery (`meshforge ops [OP...] [--sig|--long|--all] [--text]`), output capped like a call.
    Counts against max_calls, as Blender's discovery (introspection inside a `call`) does."""
    import subprocess
    calls = sum(1 for e in log if e["kind"] in ("call", "ops", "weights"))
    if cfg["surface"] != "meshforge":
        print("error: ops is only for the meshforge surface")
        return 2, {"kind": "ops", "refused": True}
    if calls >= cfg["max_calls"]:
        print(f"error: this run's limit of {cfg['max_calls']} calls is used up; run export to finish")
        return 2, {"kind": "ops", "refused": True}
    from agentbench.surfaces import truncate
    args = list(a.op) + [f for f, on in (("--sig", a.sig), ("--long", a.long), ("--all", a.all), ("--text", a.text)) if on]
    argv = [cfg["meshforge_bin"], "ops"] + args
    p = subprocess.run(argv, text=True, capture_output=True, timeout=60)
    out = truncate(p.stdout.strip() or p.stderr.strip() or f"(no output, exit {p.returncode})", cfg["max_chars"])
    print(out)
    return (0 if p.returncode == 0 else 1), {"kind": "ops", "n": calls + 1, "ok": p.returncode == 0,
                                             "args": args, "output_chars": len(out)}


def cmd_weights(a, cfg, log):
    """meshforge's automatic skin weights (a CLI command, not a JSON op), as a user would run it:
    write the session to a GLB, `meshforge weights` it against the starting file's skeleton,
    and load the skinned result back as the session (object names kept). Counts as a call, as
    Blender's in-script auto-weights do."""
    import subprocess
    import tempfile
    calls = sum(1 for e in log if e["kind"] in ("call", "ops", "weights"))
    if cfg["surface"] != "meshforge" or not cfg.get("start"):
        print("error: weights is only for the meshforge surface of a task with a starting file")
        return 2, {"kind": "weights", "refused": True}
    if calls >= cfg["max_calls"]:
        print(f"error: this run's limit of {cfg['max_calls']} calls is used up; run export to finish")
        return 2, {"kind": "weights", "refused": True}
    from agentbench.surfaces import truncate
    state = os.path.join(a.run, "state")
    sess = os.path.join(state, "session.mfs")
    with tempfile.TemporaryDirectory(dir=state) as tmp:
        pre, sk, new = (os.path.join(tmp, n) for n in ("pre.glb", "skinned.glb", "session.mfs"))
        steps = [[cfg["meshforge_bin"], "apply", "--session", sess, "-o", pre],
                 [cfg["meshforge_bin"], "weights", pre, "--skeleton-from", cfg["start"], "--out", sk],
                 None]
        out = []
        for argv in steps:
            if argv is None:   # the skinned file exists only now
                argv = [cfg["meshforge_bin"], "apply", "--in", _meshforge_in(cfg, sk), "--session", new, "-e", "[]"]
            p = subprocess.run(argv, text=True, capture_output=True, timeout=300)
            if argv[1] == "weights":
                out.append((p.stdout + p.stderr).strip())
            if p.returncode != 0:
                out.append(f"error: {' '.join(argv[1:2])} failed; nothing changed\n{(p.stdout + p.stderr)[-800:]}")
                print(truncate("\n".join(out), cfg["max_chars"]))
                return 1, {"kind": "weights", "n": calls + 1, "ok": False}
        os.replace(new, sess)
    text = truncate("\n".join(out), cfg["max_chars"])
    print(text)
    return 0, {"kind": "weights", "n": calls + 1, "ok": True, "output_chars": len(text)}


def cmd_call(a, cfg, log):
    calls = sum(1 for e in log if e["kind"] in ("call", "ops", "weights"))
    if calls >= cfg["max_calls"]:
        print(f"error: this run's limit of {cfg['max_calls']} calls is used up; run export to finish")
        return 2, {"kind": "call", "refused": True}
    data = sys.stdin.read()
    key = "commands" if cfg["surface"] == "meshforge" else "script"
    t0 = time.monotonic()
    out, ok = surface_for(cfg, a.run).call({key: data}, cfg["max_chars"])
    print(out)
    return (0 if ok else 1), {"kind": "call", "n": calls + 1, "ok": ok, "seconds": round(time.monotonic() - t0, 3),
                              "input_chars": len(data), "input_sha": hashlib.sha256(data.encode()).hexdigest()[:16],
                              "output_chars": len(out)}


def cmd_export(a, cfg):
    out = os.path.abspath(a.out)
    os.makedirs(os.path.dirname(out), exist_ok=True)
    t0 = time.monotonic()
    ok, msg = surface_for(cfg, a.run).export(out)
    entry = {"kind": "export", "ok": ok, "seconds": round(time.monotonic() - t0, 3), "out": out}
    if not ok:
        print(f"export failed: {msg.strip()[-800:]}")
        return 1, entry
    prims = glbmod.load_glb(out)
    bb = geom.bbox_of(prims)
    tris = sum(len(p["triangles"]) for p in prims)
    sha = hashlib.sha256(open(out, "rb").read()).hexdigest()
    rec = {"glb": out, "sha256": sha, "surface": cfg["surface"], "task": cfg["task"], "seed": cfg["seed"], "time": now()}
    with open(os.path.join(a.run, "receipt.json"), "w") as f:
        json.dump(rec, f, indent=1)
    with open(os.path.join(a.run, "receipts.jsonl"), "a") as f:
        f.write(json.dumps(rec) + "\n")
    r = lambda v: [round(x, 4) for x in v]
    print(json.dumps({"ok": True, "glb": out, "triangles": tris, "meshes": len(prims),
                      "bbox": {"min": r(bb["min"]), "max": r(bb["max"]), "size": r(bb["size"])} if bb else None}))
    entry["sha256"] = sha
    return 0, entry


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--run", required=False)
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("call")
    e = sub.add_parser("export")
    e.add_argument("--out", required=True)
    o = sub.add_parser("ops")
    o.add_argument("op", nargs="*")
    o.add_argument("--text", action="store_true")
    o.add_argument("--sig", action="store_true")
    o.add_argument("--all", action="store_true")
    o.add_argument("--long", action="store_true")
    i = sub.add_parser("init")
    i.add_argument("--run", dest="run_init", required=True)
    i.add_argument("--surface", required=True, choices=["meshforge", "blender"])
    i.add_argument("--task", required=True)
    i.add_argument("--seed", type=int, required=True)
    i.add_argument("--exec", default="farm", choices=["local", "farm"])
    i.add_argument("--meshforge-bin")
    i.add_argument("--blender-bin")
    i.add_argument("--farm-cache", default="agentbench")
    i.add_argument("--blender-version", default="5.0.1")
    i.add_argument("--max-calls", type=int, default=12)
    i.add_argument("--max-chars", type=int, default=8000)
    i.add_argument("--force", action="store_true")
    i.add_argument("--start", help="starting model (.glb) preloaded into the first state")
    sub.add_parser("weights")
    a = ap.parse_args()
    if a.cmd == "init":
        a.run = a.run_init
        return cmd_init(a)
    if not a.run:
        sys.exit("--run RUN_DIR is required")
    try:
        with open(os.path.join(a.run, "run.json")) as f:
            cfg = json.load(f)
    except OSError:
        sys.exit(f"error: {a.run} is not an initialised run directory")
    with open(os.path.join(a.run, ".lock"), "w") as lk:
        fcntl.flock(lk, fcntl.LOCK_EX)
        logp = os.path.join(a.run, "calls.jsonl")
        log = [json.loads(x) for x in open(logp)] if os.path.exists(logp) else []
        if a.cmd == "call":
            code, entry = cmd_call(a, cfg, log)
        elif a.cmd == "ops":
            code, entry = cmd_ops(a, cfg, log)
        elif a.cmd == "weights":
            code, entry = cmd_weights(a, cfg, log)
        else:
            code, entry = cmd_export(a, cfg)
        entry["time"] = now()
        with open(logp, "a") as f:
            f.write(json.dumps(entry) + "\n")
    sys.exit(code)


if __name__ == "__main__":
    main()
