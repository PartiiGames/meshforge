#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Scores finished subagent runs and summarises them.

  collect.py MANIFEST.jsonl --out DIR [--meshforge-bin PATH]

MANIFEST has one JSON object per run:
  {"surface": "meshforge"|"blender", "task": ID, "seed": N, "tokens": TOTAL_TOKENS,
   "glb": PATH, "run": RUN_DIR (optional), "model": NAME (optional), "tool_uses": N (optional)}
`tokens` is the subagent run's reported total usage, supplied by whoever launched it.

Control rows ({"surface": "control", "task": "control", "seed": N, "tokens": T}) measure
the fixed cost of launching a subagent (its setup, no brief, no tools). Their median is
the baseline; every run's net tokens = tokens - baseline, and the summary adds mean
net tokens per run, net tokens per passed task and the meshforge / Blender ratio on net
tokens. Rows whose tokens are still null are listed as pending and left out.

Paths: `run` and `glb` may be full paths or bare names. A missing path is looked up
by basename under the manifest's folder (runs/<name>, glb/<name>.glb), so a manifest
that is copied or moved keeps working. `--tokens FILE` merges usage reported
separately: JSONL or a JSON list of {"run": NAME_OR_PATH, "tokens": N, "tool_uses": N},
matched on the basename of `run`.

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
    calls = sum(1 for e in log if e["kind"] in ("call", "ops") and not e.get("refused"))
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


def group_stats(rows, baseline=None):
    by_task = {}
    for r in rows:
        by_task.setdefault(r["task"], []).append(r)
    p1 = [pass_at_k(len(v), sum(x["passed"] for x in v), 1) for v in by_task.values()]
    p3 = [pass_at_k(len(v), sum(x["passed"] for x in v), 3) for v in by_task.values()]
    passes = sum(r["passed"] for r in rows)
    tokens = sum(r["tokens"] for r in rows)
    passed_tokens = [r["tokens"] for r in rows if r["passed"]]
    net = tokens - baseline * len(rows) if baseline is not None else None
    net_passed = [r["tokens"] - baseline for r in rows if r["passed"]] if baseline is not None else []
    return {"tasks": len(by_task), "runs": len(rows), "passes": passes,
            "net_tokens_total": net,
            "net_tokens_per_passed_task": net / passes if net is not None and passes else None,
            "mean_net_tokens_passed_runs": sum(net_passed) / len(net_passed) if net_passed else None,
            "mean_net_tokens_per_run": net / len(rows) if net is not None and rows else None,
            "pass@1": sum(p1) / len(p1) if p1 else None,
            "pass@3": (sum(p3) / len(p3)) if p3 and all(v is not None for v in p3) else None,
            "tokens_total": tokens,
            "tokens_per_passed_task": tokens / passes if passes else None,
            "mean_tokens_passed_runs": sum(passed_tokens) / len(passed_tokens) if passed_tokens else None,
            "mean_tokens_per_run": tokens / len(rows) if rows else None}


def ratio(a, b):
    return a / b if a is not None and b not in (None, 0) else None


def median(v):
    v = sorted(v)
    n = len(v)
    return None if not n else (v[n // 2] if n % 2 else (v[n // 2 - 1] + v[n // 2]) / 2)


def summarise(rows, controls=()):
    baseline = median([c["tokens"] for c in controls])
    models = sorted({r["model"] for r in rows})
    groups = {}
    for model in models + ["ALL"]:
        for s in ("meshforge", "blender"):
            sel = [r for r in rows if r["surface"] == s and (model == "ALL" or r["model"] == model)]
            if sel:
                groups[(model, s)] = group_stats(sel, baseline)
    ratios = {}
    for model in models + ["ALL"]:
        m, b = groups.get((model, "meshforge")), groups.get((model, "blender"))
        if m and b:
            ratios[model] = {"tokens_per_passed_task": ratio(m["tokens_per_passed_task"], b["tokens_per_passed_task"]),
                             "mean_tokens_per_run": ratio(m["mean_tokens_per_run"], b["mean_tokens_per_run"]),
                             "pass@1": ratio(m["pass@1"], b["pass@1"]),
                             "net_tokens_per_passed_task": ratio(m["net_tokens_per_passed_task"], b["net_tokens_per_passed_task"]),
                             "mean_net_tokens_per_run": ratio(m["mean_net_tokens_per_run"], b["mean_net_tokens_per_run"])}
    per_task = {}
    for r in rows:
        t = per_task.setdefault(r["task"], {}).setdefault(r["surface"], {"runs": 0, "passes": 0, "tokens": 0})
        t["runs"] += 1
        t["passes"] += r["passed"]
        t["tokens"] += r["tokens"]
    return {"control": {"runs": len(controls), "tokens": [c["tokens"] for c in controls], "baseline_median": baseline},
            "groups": [{"model": k[0], "surface": k[1], **v} for k, v in groups.items()], "ratios": ratios,
            "per_task": per_task}


def fmt(v, nd=2):
    if v is None:
        return "-"
    if isinstance(v, float):
        return f"{v:,.{nd}f}" if abs(v) < 1000 else f"{v:,.0f}"
    return f"{v:,}" if isinstance(v, int) else str(v)


def markdown(summary, rows, pending=()):
    c = summary["control"]
    out = []
    if c["runs"]:
        out += [f"Control: {c['runs']} runs, tokens {', '.join(f'{t:,}' for t in c['tokens'])}; baseline (median) "
                f"{fmt(c['baseline_median'])}. Net tokens = tokens - baseline.", ""]
    else:
        out += ["Control: none in the manifest, so no net tokens.", ""]
    out += ["| model | surface | tasks | runs | passes | pass@1 | pass@3 | tokens / passed task | net tokens / passed task | mean net tokens / run | mean tokens / run |",
            "|---|---|---|---|---|---|---|---|---|---|---|"]
    for g in summary["groups"]:
        out.append(f"| {g['model']} | {g['surface']} | {g['tasks']} | {g['runs']} | {g['passes']} | {fmt(g['pass@1'])} | "
                   f"{fmt(g['pass@3'])} | {fmt(g['tokens_per_passed_task'])} | {fmt(g['net_tokens_per_passed_task'])} | "
                   f"{fmt(g['mean_net_tokens_per_run'])} | {fmt(g['mean_tokens_per_run'])} |")
    out += ["", "meshforge / Blender ratio (below 1 = meshforge uses fewer tokens):", "",
            "| model | net tokens per passed task | mean net tokens per run | tokens per passed task | mean tokens per run | pass@1 |",
            "|---|---|---|---|---|---|"]
    for model, r in summary["ratios"].items():
        out.append(f"| {model} | {fmt(r['net_tokens_per_passed_task'])} | {fmt(r['mean_net_tokens_per_run'])} | "
                   f"{fmt(r['tokens_per_passed_task'])} | {fmt(r['mean_tokens_per_run'])} | {fmt(r['pass@1'])} |")
    base = c["baseline_median"]
    out += ["", "| task | surface | runs | passes | tokens | net tokens |", "|---|---|---|---|---|---|"]
    for task, d in sorted(summary["per_task"].items()):
        for s, v in sorted(d.items()):
            net = v["tokens"] - base * v["runs"] if base is not None else None
            out.append(f"| {task} | {s} | {v['runs']} | {v['passes']} | {v['tokens']:,} | {fmt(net)} |")
    fails = [r for r in rows if not r["passed"]]
    if fails:
        out += ["", "Failed runs:", ""]
        for r in fails:
            why = [c["name"] for c in r["checks"] if not c["ok"]] + r["problems"]
            out.append(f"- {r['model']} {r['surface']} {r['task']} seed {r['seed']}: {', '.join(why)}")
    if pending:
        out += ["", f"Pending (no tokens yet, left out): {', '.join(pending)}"]
    return "\n".join(out) + "\n"


def base_name(p):
    return os.path.basename(os.path.normpath(p)) if p else None


def resolve(m, root):
    """Fills missing run/glb paths from their basenames under the manifest's folder."""
    m = dict(m)
    run = m.get("run")
    if run and not os.path.isdir(run):
        alt = os.path.join(root, "runs", base_name(run))
        if os.path.isdir(alt):
            m["run"] = alt
    glb = m.get("glb")
    if glb and not os.path.exists(glb):
        name = base_name(glb)
        alt = os.path.join(root, "glb", name if name.endswith(".glb") else name + ".glb")
        if os.path.exists(alt):
            m["glb"] = alt
    elif not glb and run:
        m["glb"] = os.path.join(root, "glb", base_name(run) + ".glb")
    return m


def load_jsonl_or_list(path):
    text = open(path).read().strip()
    if text.startswith("["):
        return json.loads(text)
    return [json.loads(x) for x in text.splitlines() if x.strip()]


def run_key(m):
    """Basename of the run dir, or the conventional run id."""
    if m.get("run"):
        return base_name(m["run"])
    return f"{m['task']}__{m['surface']}__s{m['seed']}"


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("manifest")
    ap.add_argument("--out", required=True)
    ap.add_argument("--tokens", help="usage reported separately, matched on the basename of run")
    ap.add_argument("--meshforge-bin", help="renders 4-view sheets of props (council input)")
    a = ap.parse_args()
    root = os.path.dirname(os.path.abspath(a.manifest))
    manifest = load_jsonl_or_list(a.manifest)
    if a.tokens:
        usage = {base_name(u["run"]): u for u in load_jsonl_or_list(a.tokens)}
        for m in manifest:
            u = usage.get(run_key(m))
            if u:
                m["tokens"] = u["tokens"]
                if u.get("tool_uses") is not None:
                    m["tool_uses"] = u["tool_uses"]
    controls = [m for m in manifest if m["surface"] == "control" and m.get("tokens") is not None]
    pending = [run_key(m) for m in manifest if m.get("tokens") is None]
    runs = [resolve(m, root) for m in manifest if m["surface"] != "control" and m.get("tokens") is not None]
    os.makedirs(a.out, exist_ok=True)
    rows = [score_run(m, a.out, a.meshforge_bin) for m in runs]
    summary = summarise(rows, controls)
    base = summary["control"]["baseline_median"]
    with open(os.path.join(a.out, "runs.jsonl"), "w") as f:
        for r in rows:
            r["net_tokens"] = r["tokens"] - base if base is not None else None
            f.write(json.dumps(r) + "\n")
        for c in controls:
            f.write(json.dumps({"surface": "control", "task": "control", "seed": c["seed"], "tokens": c["tokens"],
                                "tool_uses": c.get("tool_uses"), "model": c.get("model", "-")}) + "\n")
    with open(os.path.join(a.out, "summary.json"), "w") as f:
        json.dump(summary, f, indent=1)
    md = markdown(summary, rows, pending)
    with open(os.path.join(a.out, "summary.md"), "w") as f:
        f.write(md)
    print(md)


if __name__ == "__main__":
    main()
