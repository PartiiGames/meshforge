#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""The one command a benchmark subagent uses. Same shape for both surfaces.

  tool.py --run RUN_DIR call            < step input (JSON commands | Python script)
  tool.py --run RUN_DIR export --out FILE.glb
  tool.py --run RUN_DIR ops [OP] [--text]   (meshforge only: `meshforge ops`, counts as a call)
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
    cfg = {"surface": a.surface, "task": a.task, "seed": a.seed, "max_calls": a.max_calls, "max_chars": a.max_chars,
           "exec": "local" if a.surface == "meshforge" else a.exec,
           "meshforge_bin": os.path.abspath(a.meshforge_bin) if a.meshforge_bin else None,
           "blender_bin": os.path.abspath(a.blender_bin) if a.blender_bin else None,
           "farm_cache": a.farm_cache, "run_key": f"{os.path.basename(os.path.abspath(a.run))}-{int(time.time())}",
           "blender_version": a.blender_version, "created": now()}
    if a.surface == "meshforge" and not cfg["meshforge_bin"]:
        sys.exit("--meshforge-bin is required for the meshforge surface")
    if a.surface == "blender" and cfg["exec"] == "local" and not cfg["blender_bin"]:
        sys.exit("--blender-bin is required for --exec local")
    with open(os.path.join(a.run, "run.json"), "w") as f:
        json.dump(cfg, f, indent=1)
    print(json.dumps(cfg))


def cmd_ops(a, cfg, log):
    """meshforge's own discovery (`meshforge ops [OP] [--text]`), output capped like a call.
    Counts against max_calls, as Blender's discovery (introspection inside a `call`) does."""
    import subprocess
    calls = sum(1 for e in log if e["kind"] in ("call", "ops"))
    if cfg["surface"] != "meshforge":
        print("error: ops is only for the meshforge surface")
        return 2, {"kind": "ops", "refused": True}
    if calls >= cfg["max_calls"]:
        print(f"error: this run's limit of {cfg['max_calls']} calls is used up; run export to finish")
        return 2, {"kind": "ops", "refused": True}
    from agentbench.surfaces import truncate
    argv = [cfg["meshforge_bin"], "ops"] + ([a.op] if a.op else []) + (["--text"] if a.text else [])
    p = subprocess.run(argv, text=True, capture_output=True, timeout=60)
    out = truncate(p.stdout.strip() or p.stderr.strip() or f"(no output, exit {p.returncode})", cfg["max_chars"])
    print(out)
    return (0 if p.returncode == 0 else 1), {"kind": "ops", "n": calls + 1, "ok": p.returncode == 0,
                                             "args": ([a.op] if a.op else []) + (["--text"] if a.text else []), "output_chars": len(out)}


def cmd_call(a, cfg, log):
    calls = sum(1 for e in log if e["kind"] in ("call", "ops"))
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
    with open(os.path.join(a.run, "receipt.json"), "w") as f:
        json.dump({"glb": out, "sha256": sha, "surface": cfg["surface"], "task": cfg["task"], "seed": cfg["seed"],
                   "time": now()}, f, indent=1)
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
    o.add_argument("op", nargs="?")
    o.add_argument("--text", action="store_true")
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
        else:
            code, entry = cmd_export(a, cfg)
        entry["time"] = now()
        with open(logp, "a") as f:
            f.write(json.dumps(entry) + "\n")
    sys.exit(code)


if __name__ == "__main__":
    main()
