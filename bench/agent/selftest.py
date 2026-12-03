#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""End-to-end self-test of the subagent kit without any model: scripted replays
(agentbench/replays.py) drive subagent/tool.py on both surfaces exactly as an agent
would (init, call x N on stdin, export), then collect.py scores them with made-up token
counts. Expected: part_hex_nut and prop_table pass, part_plate_4holes (2 of 4 holes)
fails, on each surface. Also runs the guide's own bpy examples, so the Blender brief
is known to work. Exits non-zero on any unexpected result.

  selftest.py --meshforge-bin PATH [--blender-bin PATH | --blender-exec farm] --out DIR
"""
import argparse
import json
import os
import re
import subprocess
import sys

AGENT_DIR = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, AGENT_DIR)
from agentbench.replays import REPLAYS  # noqa: E402
from agentbench.surfaces import BlenderSurface  # noqa: E402

TOOL = os.path.join(AGENT_DIR, "subagent", "tool.py")
EXPECT = {"part_hex_nut": True, "prop_table": True, "part_plate_4holes": False}


def sh(args, stdin=None):
    p = subprocess.run([sys.executable, TOOL] + args, input=stdin, text=True, capture_output=True)
    return p.returncode, p.stdout + p.stderr


def guide_examples(blender_bin, outdir):
    """Runs the reference's helper functions and worked examples in Blender."""
    text = open(os.path.join(AGENT_DIR, "subagent", "blender.md")).read()
    blocks = re.findall(r"```python\n(.*?)```", text, re.S)
    pick = lambda needle: next(b for b in blocks if needle in b)
    script = "\n".join([pick("def apply_modifiers"), pick("def report"), pick("def components"),
                        pick('bmesh.ops.create_cube(bm, size=1.0, matrix=Matrix.Translation((0, 0, 0.5)))'),
                        pick("drill = bpy.context.active_object"), pick("bmesh.ops.spin("),
                        "me = bpy.data.meshes.new('lathe'); bm.to_mesh(me); bm.free()\n"
                        "o = bpy.data.objects.new('lathe', me); bpy.context.scene.collection.objects.link(o)\n"
                        "report(o); report(plate)\n"
                        "bm2 = bmesh.new(); bm2.from_mesh(plate.data); bm2.verts.index_update(); print('plate parts', components(bm2))\n"])
    s = BlenderSurface(blender_bin)
    s.reset(os.path.join(outdir, "guide_examples"))
    out, ok = s.call({"script": script}, 20000)
    print("--- guide examples ---\n" + out)
    vols = [float(v) for v in re.findall(r"volume (-?[\d.]+)", out)]
    bad = [l for l in out.splitlines() if re.search(r"boundary [1-9]|nonmanifold [1-9]", l)]
    return ok and len(vols) == 3 and all(v > 0 for v in vols) and not bad


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--meshforge-bin", required=True)
    ap.add_argument("--blender-bin")
    ap.add_argument("--blender-exec", default="local", choices=["local", "farm"])
    ap.add_argument("--surfaces", default="meshforge,blender")
    ap.add_argument("--out", required=True)
    a = ap.parse_args()
    out = os.path.abspath(a.out)
    os.makedirs(out, exist_ok=True)
    manifest, failures = [], []
    for surface in a.surfaces.split(","):
        for task, steps in REPLAYS[surface].items():
            run = os.path.join(out, "runs", f"{surface}__{task}")
            init = ["init", "--run", run, "--surface", surface, "--task", task, "--seed", "1", "--force",
                    "--meshforge-bin", a.meshforge_bin, "--exec", a.blender_exec if surface == "blender" else "local"]
            if a.blender_bin:
                init += ["--blender-bin", a.blender_bin]
            code, txt = sh(init)
            if code:
                failures.append(f"init {surface} {task}: {txt}")
                continue
            for i, step in enumerate(steps):
                code, txt = sh(["--run", run, "call"], stdin=step["commands"] if surface == "meshforge" else step["script"])
                print(f"[{surface} {task} call {i + 1}] exit {code}\n{txt[:1500]}")
                if code:
                    failures.append(f"{surface} {task} call {i + 1} failed: {txt[-500:]}")
            logged = [f for f in os.listdir(os.path.join(run, "state")) if f.endswith(".out.json")]
            if len(logged) != len(steps):
                failures.append(f"{surface} {task}: {len(logged)} logged replies for {len(steps)} calls")
            glb = os.path.join(out, "glb", f"{surface}__{task}.glb")
            code, txt = sh(["--run", run, "export", "--out", glb])
            print(f"[{surface} {task} export] exit {code}: {txt[:600]}")
            if code:
                failures.append(f"{surface} {task} export failed: {txt[-500:]}")
            manifest.append({"surface": surface, "task": task, "seed": 1, "tokens": 1000 * (len(steps) + 1),
                             "glb": glb, "run": run, "model": "replay", "tool_uses": len(steps) + 1})
    # the call limit: a 13th call on a fresh run must be refused
    lim = os.path.join(out, "runs", "limit")
    sh(["init", "--run", lim, "--surface", "meshforge", "--task", "part_hex_nut", "--seed", "1", "--force",
        "--meshforge-bin", a.meshforge_bin, "--max-calls", "2"])
    codes = [sh(["--run", lim, "call"], stdin='{"op":"query"}')[0] for _ in range(3)]
    if codes != [0, 0, 2]:
        failures.append(f"call limit not enforced: exit codes {codes}")
    with open(os.path.join(out, "manifest.jsonl"), "w") as f:
        for m in manifest:
            f.write(json.dumps(m) + "\n")
    p = subprocess.run([sys.executable, os.path.join(AGENT_DIR, "collect.py"), os.path.join(out, "manifest.jsonl"),
                        "--out", os.path.join(out, "collected"), "--meshforge-bin", a.meshforge_bin], text=True, capture_output=True)
    print(p.stdout + p.stderr)
    if p.returncode:
        failures.append("collect.py failed")
    else:
        for line in open(os.path.join(out, "collected", "runs.jsonl")):
            r = json.loads(line)
            if r["passed"] != EXPECT[r["task"]]:
                failures.append(f"{r['surface']} {r['task']}: passed={r['passed']}, expected {EXPECT[r['task']]}: "
                                f"{[c for c in r['checks'] if not c['ok']]} {r['problems']}")
            if r["kind"] == "prop" and not r["render"]:
                failures.append(f"{r['surface']} {r['task']}: no render")
    if "blender" in a.surfaces and a.blender_exec == "local":
        if not guide_examples(a.blender_bin, out):
            failures.append("the Blender reference's examples did not all run cleanly")
    print("\nSELFTEST " + ("FAILED:\n- " + "\n- ".join(failures) if failures else "OK"))
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
