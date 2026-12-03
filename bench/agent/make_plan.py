#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Prepares a batch of subagent runs: one initialised run directory, one brief and one
GLB target per (task, surface, seed), plus a manifest to fill in and a launch list.

  make_plan.py --root DIR --tasks part_plate_4holes,prop_chair --seeds 1
               --meshforge-bin PATH [--blender-exec farm | --blender-exec local --blender-bin PATH]

Writes DIR/briefs/<run>.md (the whole prompt of a fresh subagent), DIR/runs/<run>/,
DIR/manifest.todo.jsonl (fill "tokens" and "tool_uses" from each subagent's reported
usage, save as manifest.jsonl, then run collect.py) and DIR/PLAN.md.
"""
import argparse
import json
import os
import subprocess
import sys

AGENT_DIR = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, AGENT_DIR)
from agentbench import prompts  # noqa: E402

TOOL = os.path.join(AGENT_DIR, "subagent", "tool.py")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--root", required=True)
    ap.add_argument("--tasks", required=True)
    ap.add_argument("--surfaces", default="meshforge,blender")
    ap.add_argument("--seeds", type=int, default=1)
    ap.add_argument("--meshforge-bin", required=True)
    ap.add_argument("--blender-exec", default="farm", choices=["farm", "local"])
    ap.add_argument("--blender-bin")
    ap.add_argument("--farm-cache", default="agentbench")
    ap.add_argument("--model", default="subagent", help="label for the manifest (the model the subagents run on)")
    a = ap.parse_args()
    root = os.path.abspath(a.root)
    for d in ("briefs", "runs", "glb"):
        os.makedirs(os.path.join(root, d), exist_ok=True)
    rows, plan = [], []
    for seed in range(1, a.seeds + 1):
        for tid in a.tasks.split(","):
            with open(os.path.join(AGENT_DIR, "tasks", f"{tid}.json")) as f:
                task = json.load(f)
            for surface in a.surfaces.split(","):
                rid = f"{tid}__{surface}__s{seed}"
                run = os.path.join(root, "runs", rid)
                glb = os.path.join(root, "glb", f"{rid}.glb")
                cmd = [sys.executable, TOOL, "init", "--run", run, "--surface", surface, "--task", tid, "--seed", str(seed),
                       "--meshforge-bin", os.path.abspath(a.meshforge_bin), "--exec", a.blender_exec, "--farm-cache", a.farm_cache]
                if a.blender_bin:
                    cmd += ["--blender-bin", os.path.abspath(a.blender_bin)]
                subprocess.run(cmd, check=True, capture_output=True)
                text = prompts.brief(surface, task, TOOL, run, glb)
                bp = os.path.join(root, "briefs", f"{rid}.md")
                with open(bp, "w") as f:
                    f.write(text)
                rows.append({"surface": surface, "task": tid, "seed": seed, "tokens": None, "tool_uses": None,
                             "glb": glb, "run": run, "model": a.model})
                plan.append((rid, bp, len(text)))
    with open(os.path.join(root, "manifest.todo.jsonl"), "w") as f:
        for r in rows:
            f.write(json.dumps(r) + "\n")
    lines = [f"# Agent benchmark plan: {len(plan)} runs", "",
             "Launch each run as a FRESH subagent (not a fork), general-purpose type, same model for every run, "
             "prompt = the whole brief file, Bash allowed. Runs are independent and may go in parallel "
             "(Blender calls queue on the farm).", "",
             "| run | brief | brief chars |", "|---|---|---|"]
    lines += [f"| {rid} | {bp} | {n:,} |" for rid, bp, n in plan]
    lines += ["", "After each run: put the subagent's reported total tokens and tool uses into its row of "
              "manifest.todo.jsonl (`tokens`, `tool_uses`), save the file as manifest.jsonl, then:", "",
              f"    python3 {os.path.join(AGENT_DIR, 'collect.py')} {os.path.join(root, 'manifest.jsonl')} "
              f"--out {os.path.join(root, 'collected')} --meshforge-bin {os.path.abspath(a.meshforge_bin)}", ""]
    with open(os.path.join(root, "PLAN.md"), "w") as f:
        f.write("\n".join(lines))
    print("\n".join(lines))


if __name__ == "__main__":
    main()
