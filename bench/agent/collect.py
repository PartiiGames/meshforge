#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Scores finished subagent runs and summarises them.

  collect.py MANIFEST.jsonl --out DIR [--meshforge-bin PATH]

MANIFEST has one JSON object per run:
  {"surface": "meshforge"|"blender", "task": ID, "seed": N, "tokens": TOTAL_TOKENS,
   "glb": PATH, "run": RUN_DIR (optional), "model": NAME (optional), "tool_uses": N (optional)}
`tokens` is the subagent run's reported total usage, supplied by whoever launched it.

A run passes when the GLB meets every rule of the task's spec, and, when `run` is given,
the GLB matches the receipt `tool.py export` wrote (sha256) and the run stayed within its
call limit; `tool_uses` above the limit (12) fails the run too.

Writes DIR/runs.jsonl (one scored row per run), DIR/summary.json and DIR/summary.md:
pass@1, pass@3 (unbiased estimator, needs 3+ seeds per task), tokens per passed task
(all tokens of the group / passed runs) and mean tokens of passed runs, per model and
surface, plus the meshforge / Blender ratios. Props get a 4-view render
(front, side, top, iso) from meshforge's CPU renderer for the later blind council.
"""
import argparse
import hashlib
import json
import math
import os
import sys

AGENT_DIR = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, AGENT_DIR)

from agentbench.score import score_glb  # noqa: E402
from agentbench.surfaces import render_views  # noqa: E402

MAX_TOOL_USES = 12


def load_task(tid):
    with open(os.path.join(AGENT_DIR, "tasks", f"{tid}.json")) as f:
        return json.load(f)


def verify_run(run_dir, glb):
    problems = []
    try:
        cfg = json.load(open(os.path.join(run_dir, "run.json")))
        rec = json.load(open(os.path.join(run_dir, "receipt.json")))
    except OSError as e:
        return [f"run dir unreadable: {e}"], None
    sha = hashlib.sha256(open(glb, "rb").read()).hexdigest() if os.path.exists(glb) else None
    if rec.get("sha256") != sha:
        problems.append("GLB does not match the export receipt")
    logp = os.path.join(run_dir, "calls.jsonl")
    log = [json.loads(x) for x in open(logp)] if os.path.exists(logp) else []
    calls = sum(1 for e in log if e["kind"] == "call" and not e.get("refused"))
    if calls > cfg["max_calls"]:
        problems.append(f"{calls} calls > limit {cfg['max_calls']}")
    return problems, {"calls": calls, "call_errors": sum(1 for e in log if e["kind"] == "call" and e.get("ok") is False),
                      "tool_seconds": round(sum(e.get("seconds", 0) for e in log), 2), "surface": cfg["surface"],
                      "task": cfg["task"], "seed": cfg["seed"]}


def score_run(m, outdir, meshforge_bin):
    task = load_task(m["task"])
    glb = m["glb"]
    res = score_glb(glb, task["score"]) if os.path.exists(glb) else {
        "passed": False, "checks": [{"name": "glb", "ok": False, "value": "missing", "expected": glb}], "metrics": {}}
    problems, runinfo = [], None
    if m.get("run"):
        problems, runinfo = verify_run(m["run"], glb)
        if runinfo and (runinfo["surface"], runinfo["task"], runinfo["seed"]) != (m["surface"], m["task"], m["seed"]):
            problems.append("manifest surface/task/seed differ from the run directory")
    if m.get("tool_uses") is not None and m["tool_uses"] > MAX_TOOL_USES:
        problems.append(f"{m['tool_uses']} tool uses > {MAX_TOOL_USES}")
    render = None
    if task["kind"] == "prop" and meshforge_bin and os.path.exists(glb):
        os.makedirs(os.path.join(outdir, "renders"), exist_ok=True)
        rid = hashlib.sha256(f"{m.get('model', '')}|{m['surface']}|{m['task']}|{m['seed']}".encode()).hexdigest()[:10]
        png = os.path.join(outdir, "renders", f"{m['task']}__{rid}.png")   # blind name; the key is in runs.jsonl
        ok, _ = render_views(meshforge_bin, glb, png)
        render = png if ok else None
    return {"model": m.get("model", "-"), "surface": m["surface"], "task": m["task"], "kind": task["kind"],
            "seed": m["seed"], "tokens": int(m["tokens"]), "tool_uses": m.get("tool_uses"),
            "passed": bool(res["passed"]) and not problems, "spec_passed": bool(res["passed"]), "problems": problems,
            "checks": res["checks"], "metrics": res["metrics"], "run": runinfo, "glb": glb, "render": render}


def pass_at_k(n, c, k):
    if n < k:
        return None
    if n - c < k:
        return 1.0
    return 1.0 - math.comb(n - c, k) / math.comb(n, k)


def group_stats(rows):
    by_task = {}
    for r in rows:
        by_task.setdefault(r["task"], []).append(r)
    p1 = [pass_at_k(len(v), sum(x["passed"] for x in v), 1) for v in by_task.values()]
    p3 = [pass_at_k(len(v), sum(x["passed"] for x in v), 3) for v in by_task.values()]
    passes = sum(r["passed"] for r in rows)
    tokens = sum(r["tokens"] for r in rows)
    passed_tokens = [r["tokens"] for r in rows if r["passed"]]
    return {"tasks": len(by_task), "runs": len(rows), "passes": passes,
            "pass@1": sum(p1) / len(p1) if p1 else None,
            "pass@3": (sum(p3) / len(p3)) if p3 and all(v is not None for v in p3) else None,
            "tokens_total": tokens,
            "tokens_per_passed_task": tokens / passes if passes else None,
            "mean_tokens_passed_runs": sum(passed_tokens) / len(passed_tokens) if passed_tokens else None,
            "mean_tokens_per_run": tokens / len(rows) if rows else None}


def ratio(a, b):
    return a / b if a is not None and b not in (None, 0) else None


def summarise(rows):
    models = sorted({r["model"] for r in rows})
    groups = {}
    for model in models + ["ALL"]:
        for s in ("meshforge", "blender"):
            sel = [r for r in rows if r["surface"] == s and (model == "ALL" or r["model"] == model)]
            if sel:
                groups[(model, s)] = group_stats(sel)
    ratios = {}
    for model in models + ["ALL"]:
        m, b = groups.get((model, "meshforge")), groups.get((model, "blender"))
        if m and b:
            ratios[model] = {"tokens_per_passed_task": ratio(m["tokens_per_passed_task"], b["tokens_per_passed_task"]),
                             "mean_tokens_per_run": ratio(m["mean_tokens_per_run"], b["mean_tokens_per_run"]),
                             "pass@1": ratio(m["pass@1"], b["pass@1"])}
    per_task = {}
    for r in rows:
        t = per_task.setdefault(r["task"], {}).setdefault(r["surface"], {"runs": 0, "passes": 0, "tokens": 0})
        t["runs"] += 1
        t["passes"] += r["passed"]
        t["tokens"] += r["tokens"]
    return {"groups": [{"model": k[0], "surface": k[1], **v} for k, v in groups.items()], "ratios": ratios,
            "per_task": per_task}


def fmt(v, nd=2):
    if v is None:
        return "-"
    if isinstance(v, float):
        return f"{v:,.{nd}f}" if abs(v) < 1000 else f"{v:,.0f}"
    return f"{v:,}" if isinstance(v, int) else str(v)


def markdown(summary, rows):
    out = ["| model | surface | tasks | runs | passes | pass@1 | pass@3 | tokens / passed task | mean tokens of passed runs | mean tokens / run |",
           "|---|---|---|---|---|---|---|---|---|---|"]
    for g in summary["groups"]:
        out.append(f"| {g['model']} | {g['surface']} | {g['tasks']} | {g['runs']} | {g['passes']} | {fmt(g['pass@1'])} | "
                   f"{fmt(g['pass@3'])} | {fmt(g['tokens_per_passed_task'])} | {fmt(g['mean_tokens_passed_runs'])} | {fmt(g['mean_tokens_per_run'])} |")
    out += ["", "meshforge / Blender ratio (below 1 = meshforge uses fewer tokens):", "",
            "| model | tokens per passed task | mean tokens per run | pass@1 |", "|---|---|---|---|"]
    for model, r in summary["ratios"].items():
        out.append(f"| {model} | {fmt(r['tokens_per_passed_task'])} | {fmt(r['mean_tokens_per_run'])} | {fmt(r['pass@1'])} |")
    out += ["", "| task | surface | runs | passes | tokens |", "|---|---|---|---|---|"]
    for task, d in sorted(summary["per_task"].items()):
        for s, v in sorted(d.items()):
            out.append(f"| {task} | {s} | {v['runs']} | {v['passes']} | {v['tokens']:,} |")
    fails = [r for r in rows if not r["passed"]]
    if fails:
        out += ["", "Failed runs:", ""]
        for r in fails:
            why = [c["name"] for c in r["checks"] if not c["ok"]] + r["problems"]
            out.append(f"- {r['model']} {r['surface']} {r['task']} seed {r['seed']}: {', '.join(why)}")
    return "\n".join(out) + "\n"


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("manifest")
    ap.add_argument("--out", required=True)
    ap.add_argument("--meshforge-bin", help="renders 4-view sheets of props (council input)")
    a = ap.parse_args()
    with open(a.manifest) as f:
        manifest = [json.loads(x) for x in f if x.strip()]
    os.makedirs(a.out, exist_ok=True)
    rows = [score_run(m, a.out, a.meshforge_bin) for m in manifest]
    with open(os.path.join(a.out, "runs.jsonl"), "w") as f:
        for r in rows:
            f.write(json.dumps(r) + "\n")
    summary = summarise(rows)
    with open(os.path.join(a.out, "summary.json"), "w") as f:
        json.dump(summary, f, indent=1)
    md = markdown(summary, rows)
    with open(os.path.join(a.out, "summary.md"), "w") as f:
        f.write(md)
    print(md)


if __name__ == "__main__":
    main()
