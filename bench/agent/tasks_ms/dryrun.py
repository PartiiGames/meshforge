#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Dry run of the multi-step checks, no agents: drives tool.py exactly as an agent would
(init --start, call / weights, export after every step) with the hand-made solutions in
tasks_ms/solutions/, then scores the step files with collect.py's scorer.

  dryrun.py --surface meshforge|blender --meshforge-bin M [--blender-bin B] --out DIR [TASK ...]
Also checks that the unedited starting file fails step 1. Exits 1 if any step misses."""
import argparse
import json
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
AGENT = os.path.dirname(HERE)
sys.path.insert(0, AGENT)
sys.path.insert(0, os.path.join(HERE, "solutions"))
from agentbench.score import score_glb  # noqa: E402
from agentbench.starts import write_start  # noqa: E402
from collect import load_task, score_steps  # noqa: E402

TOOL = os.path.join(AGENT, "subagent", "tool.py")


def tool(run, *args, stdin=None):
    p = subprocess.run([sys.executable, TOOL, "--run", run, *args], input=stdin, text=True, capture_output=True)
    return p.returncode, p.stdout + p.stderr


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--surface", required=True, choices=["meshforge", "blender"])
    ap.add_argument("--meshforge-bin", required=True)
    ap.add_argument("--blender-bin")
    ap.add_argument("--out", required=True)
    ap.add_argument("tasks", nargs="*")
    a = ap.parse_args()
    if a.surface == "meshforge":
        from meshforge import SOLUTIONS
    else:
        from blender import SOLUTIONS
    bad = 0
    for tid in a.tasks or sorted(SOLUTIONS):
        task = load_task(tid)
        start = os.path.join(a.out, "starts", tid + ".glb")
        os.makedirs(os.path.dirname(start), exist_ok=True)
        write_start(tid, start)
        neg = score_glb(start, task["steps"][0]["score"])
        run = os.path.join(a.out, "runs", f"{tid}__{a.surface}")
        init = [sys.executable, TOOL, "init", "--run", run, "--surface", a.surface, "--task", tid, "--seed", "0",
                "--exec", "local", "--meshforge-bin", a.meshforge_bin, "--start", start, "--force",
                "--max-calls", str(8 * len(task["steps"]))]
        if a.blender_bin:
            init += ["--blender-bin", a.blender_bin]
        p = subprocess.run(init, text=True, capture_output=True)
        if p.returncode:
            print(tid, "init failed", (p.stdout + p.stderr)[-600:])
            bad += 1
            continue
        glbs = []
        for k, sol in enumerate(SOLUTIONS[tid], 1):
            if sol == "weights":
                code, out = tool(run, "weights")
            else:
                code, out = tool(run, "call", stdin=sol if isinstance(sol, str) else json.dumps(sol))
            if code:
                print(f"{tid} step {k}: call failed: {out[-800:]}")
            g = os.path.join(a.out, "glb", f"{tid}__{a.surface}__s{k}.glb")
            code, out = tool(run, "export", "--out", g)
            if code:
                print(f"{tid} step {k}: export failed: {out[-400:]}")
            glbs.append(g)
        res = score_steps(task, glbs)
        miss = [c for c in res["checks"] if not c["ok"]]
        steps = " ".join(f"s{k}={'ok' if res['metrics'].get(f'step{k}', {}).get('passed') else 'FAIL'}" for k in range(1, len(task["steps"]) + 1))
        print(f"{tid:13s} {a.surface:9s} {steps}   start fails step 1: {not neg['passed']}")
        for c in miss[:8]:
            print("    FAILED", c["name"], c["value"], c["expected"])
        bad += (not res["passed"]) + neg["passed"]
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
