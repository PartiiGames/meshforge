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


def plan_edit(a, root, task, surface, seed, skill_md):
    """One multi-step edit run: the starting file (built by agentbench.starts, same bytes on both surfaces),
    the run dir preloaded with it, the first brief and one follow-up file per later step."""
    from agentbench.starts import write_start
    tid, n = task["id"], len(task["steps"])
    os.makedirs(os.path.join(root, "starts"), exist_ok=True)
    start = os.path.join(root, "starts", f"{tid}.glb")
    sha = write_start(tid, start)
    rid = f"{tid}__{surface}__s{seed}"
    run = os.path.join(root, "runs", rid)
    glbs = [os.path.join(root, "glb", f"{rid}__step{k}.glb") for k in range(1, n + 1)]
    cmd = [sys.executable, TOOL, "init", "--run", run, "--surface", surface, "--task", tid, "--seed", str(seed),
           "--meshforge-bin", os.path.abspath(a.meshforge_bin), "--exec", "local", "--start", start,
           "--max-calls", str(8 * n), "--force"]
    if a.blender_bin:
        cmd += ["--blender-bin", os.path.abspath(a.blender_bin)]
    subprocess.run(cmd, check=True, capture_output=True)
    first, follow = prompts.brief_edit(surface, task, TOOL, run, glbs, skill_md)
    bp = os.path.join(root, "briefs", f"{rid}.md")
    with open(bp, "w") as f:
        f.write(first)
    for k, text in enumerate(follow, 2):
        with open(os.path.join(root, "briefs", f"{rid}.step{k}.md"), "w") as f:
            f.write(text)
    row = {"surface": surface, "task": tid, "seed": seed, "tokens": None, "tool_uses": None, "turns": n,
           "steps": glbs, "run": run, "model": a.model, "start_sha256": sha}
    return [row], [(rid, bp, len(first) + sum(len(t) for t in follow))]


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
    ap.add_argument("--controls", type=int, default=0, help="control runs: a brief that only replies 'ok' (fixed-cost baseline)")
    ap.add_argument("--meshforge-brief", default="full", choices=["full", "trim"],
                    help="meshforge reference in briefs/: full, or trim (same length as the Blender reference); "
                         "the other variant is written to briefs-alt/ for meshforge runs")
    ap.add_argument("--brief-version", default="v1", choices=["v1", "v2"],
                    help="v2: SKILL.md + `meshforge ops` vs a short Blender guide + introspection (run 2)")
    ap.add_argument("--skill-md", help="v2: the SKILL.md to embed (from the meshforge commit under test)")
    ap.add_argument("--control-turns", default="", help="multi-turn controls, e.g. 2,3: each gets --controls runs "
                    "of a k-turn conversation (the fixed cost netted from k-step edit runs)")
    ap.add_argument("--ops-help", choices=["full", "short"], default="full",
                    help="meshforge discovery text: full (`ops OP` in full, meshforge before token-lean) or short "
                         "(`ops OP` short by default, `--long` in full)")
    a = ap.parse_args()
    if a.ops_help == "short":
        prompts.use_short_ops_help()
    skill_md = open(a.skill_md).read() if a.skill_md else None
    if a.brief_version == "v2" and not skill_md:
        sys.exit("--brief-version v2 needs --skill-md")
    root = os.path.abspath(a.root)
    for d in ("briefs", "briefs-alt", "runs", "glb"):
        os.makedirs(os.path.join(root, d), exist_ok=True)
    rows, plan = [], []
    for seed in range(1, a.seeds + 1):
        for tid in a.tasks.split(","):
            if os.path.exists(os.path.join(AGENT_DIR, "tasks_ms", f"{tid}.json")):
                if a.brief_version != "v2":
                    sys.exit("multi-step tasks need --brief-version v2")
                with open(os.path.join(AGENT_DIR, "tasks_ms", f"{tid}.json")) as f:
                    task = json.load(f)
                for surface in a.surfaces.split(","):
                    rows_, plan_ = plan_edit(a, root, task, surface, seed, skill_md)
                    rows += rows_
                    plan += plan_
                continue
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
                trim = a.meshforge_brief == "trim"
                if a.brief_version == "v2":
                    text = prompts.brief_v2(surface, task, TOOL, run, glb, skill_md)
                else:
                    text = prompts.brief(surface, task, TOOL, run, glb, trim=trim)
                bp = os.path.join(root, "briefs", f"{rid}.md")
                with open(bp, "w") as f:
                    f.write(text)
                if surface == "meshforge" and a.brief_version == "v1":
                    with open(os.path.join(root, "briefs-alt", f"{rid}.md"), "w") as f:
                        f.write(prompts.brief(surface, task, TOOL, run, glb, trim=not trim))
                rows.append({"surface": surface, "task": tid, "seed": seed, "tokens": None, "tool_uses": None,
                             "glb": glb, "run": run, "model": a.model})
                plan.append((rid, bp, len(text)))
    for n in range(1, a.controls + 1):
        rid = f"control__none__s{n}"
        bp = os.path.join(root, "briefs", f"{rid}.md")
        with open(bp, "w") as f:
            f.write(prompts.CONTROL_BRIEF)
        rows.append({"surface": "control", "task": "control", "seed": n, "tokens": None, "tool_uses": None,
                     "run": rid, "model": a.model})
        plan.append((rid, bp, len(prompts.CONTROL_BRIEF)))
    for turns in [int(x) for x in a.control_turns.split(",") if x]:
        for n in range(1, a.controls + 1):
            rid = f"control__t{turns}__s{n}"
            bp = os.path.join(root, "briefs", f"{rid}.md")
            with open(bp, "w") as f:
                f.write(prompts.CONTROL_BRIEF)
            for k in range(2, turns + 1):
                with open(os.path.join(root, "briefs", f"{rid}.step{k}.md"), "w") as f:
                    f.write(prompts.CONTROL_MULTI[(k - 2) % 2] + "\n")
            rows.append({"surface": "control", "task": "control", "seed": n, "turns": turns, "tokens": None,
                         "tool_uses": None, "run": rid, "model": a.model})
            plan.append((rid, bp, len(prompts.CONTROL_BRIEF)))
    with open(os.path.join(root, "manifest.todo.jsonl"), "w") as f:
        for r in rows:
            f.write(json.dumps(r) + "\n")
    lines = [f"# Agent benchmark plan: {len(plan)} runs", "",
             "Launch each run as a FRESH subagent (not a fork), general-purpose type, same model for every run, "
             "prompt = the whole brief file, Bash allowed. Runs are independent and may go in parallel "
             f"(Blender: {a.blender_exec}). meshforge briefs use the {a.meshforge_brief} reference; briefs-alt/ holds the "
             "other variant for the same runs. Control runs (control__none__sN) get only their brief and should use no tools.", "",
             "Multi-step runs (and control__tK runs): briefs/<run>.md is the first prompt; briefs/<run>.stepK.md are the "
             "next steps, sent in order to the SAME subagent (SendMessage to its id) each time it has finished the step "
             "before, on both surfaces alike. Record every turn's reported tokens and tool uses: usage.jsonl gets "
             '`{"run": ID, "tokens": T, "tool_uses": N, "turn_tokens": [t1, t2, ...]}` where tokens and tool_uses cover '
             "the whole conversation (see FAIRNESS in README.md for how they are read).", "",
             "| run | brief | brief chars |", "|---|---|---|"]
    lines += [f"| {rid} | {bp} | {n:,} |" for rid, bp, n in plan]
    lines += ["", "After the runs: either fill `tokens` and `tool_uses` in manifest.todo.jsonl and save it as manifest.jsonl, "
              "or keep it and write usage.jsonl with one line per finished run, "
              '`{"run": "<run id>", "tokens": N, "tool_uses": N}` (matched on the run id), then:', "",
              f"    python3 {os.path.join(AGENT_DIR, 'collect.py')} {os.path.join(root, 'manifest.todo.jsonl')} "
              f"--tokens {os.path.join(root, 'usage.jsonl')} --out {os.path.join(root, 'collected')} "
              f"--meshforge-bin {os.path.abspath(a.meshforge_bin)}", "",
              "Runs without tokens are listed as pending and left out, so collect.py can run while runs are still going.", ""]
    with open(os.path.join(root, "PLAN.md"), "w") as f:
        f.write("\n".join(lines))
    print("\n".join(lines))


if __name__ == "__main__":
    main()
