#!/usr/bin/env python3
"""Compares measured start-up/memory numbers with budgets.toml (see
docs/budgets.md). scripts/budgets.sh runs it.

    check.py --budgets budgets.toml --measured DIR --out bench-results/budgets-<sha>.json \
        --sha SHA --node NODE [--job ID] [--markdown docs-table.md]

DIR holds the measurement files: sizes.json, native.json, and wasm-*.json
(one JSON object per line, from wasm.mjs). They are flattened into metric
names (wasm.full.gzip_bytes, native.start_cube_ms, ...). Every budget key
(fnmatch patterns allowed: wasm.prop.*.linear_memory_bytes) must match at
least one metric, or the check fails: a budget nobody measured is a breach.

Metrics ending in _ms are timings. Timings are gated only when NODE is in
[timing].nodes, against budget * [timing].tolerance; elsewhere they are
recorded as "info". Sizes and memory are gated everywhere.
Exit 0 when nothing breaches, 1 on any breach or missing metric.
"""
import argparse
import fnmatch
import glob
import json
import os
import sys
import time
import tomllib


def flatten(measured):
    m = {}
    sizes = json.load(open(os.path.join(measured, "sizes.json")))
    for build, s in sizes.items():
        m[f"wasm.{build}.raw_bytes"] = s["raw_bytes"]
        m[f"wasm.{build}.gzip_bytes"] = s["gzip_bytes"]
    for f in sorted(glob.glob(os.path.join(measured, "wasm-*.json"))):
        build = os.path.basename(f)[len("wasm-"):-len(".json")]
        for line in open(f):
            if not line.strip():
                continue
            r = json.loads(line)
            if "runs" in r and "total_ms_median" in r:
                m[f"wasm.{build}.init_ms"] = r["total_ms_median"]
                m[f"wasm.{build}.compile_ms"] = r["compile_ms_median"]
                m[f"wasm.{build}.instantiate_ms"] = r["instantiate_ms_median"]
                m[f"wasm.{build}.our_init_ms"] = r["our_init_ms_median"]
            else:
                key = f"prop.{r['prop']}" if "prop" in r else "body"
                for k_in, k_out in [("wasm_memory_bytes", "linear_memory_bytes"),
                                    ("js_heap_peak_bytes", "js_heap_peak_bytes"),
                                    ("rss_peak_bytes", "rss_peak_bytes"), ("ms", "ms")]:
                    m[f"wasm.{build}.{key}.{k_out}"] = r[k_in]
    n = json.load(open(os.path.join(measured, "native.json")))
    m["native.binary_bytes"] = n["binary_bytes"]
    for k in ["start_ops", "start_cube", "start_cube_cold"]:
        m[f"native.{k}_ms"] = n[k]["median_ms"]
        m[f"native.{k}.rss_bytes"] = n[k]["peak_rss_bytes"]
    for p, r in n["props"].items():
        m[f"native.prop.{p}.rss_bytes"] = r["peak_rss_bytes"]
        m[f"native.prop.{p}.ms"] = r["ms"]
    m["native.body.rss_bytes"] = n["body"]["peak_rss_bytes"]
    m["native.body.ms"] = n["body"]["ms"]
    return m


def human(metric, v):
    if v is None:
        return "-"
    if metric.endswith("bytes"):
        return f"{v / 1048576:.2f} MiB" if v >= 1048576 else f"{v / 1024:.1f} KiB"
    if metric.endswith("_ms") or metric.endswith(".ms"):
        return f"{v:.1f} ms" if v >= 10 else f"{v:.2f} ms"
    return str(v)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--budgets", required=True)
    ap.add_argument("--measured", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--sha", required=True)
    ap.add_argument("--node", required=True)
    ap.add_argument("--job", default="")
    ap.add_argument("--markdown")
    a = ap.parse_args()

    cfg = tomllib.load(open(a.budgets, "rb"))
    timing = cfg.get("timing", {})
    tol = float(timing.get("tolerance", 1.0))
    timing_gated = a.node in timing.get("nodes", [])
    budgets = cfg["budgets"]
    metrics = flatten(a.measured)

    rows, breaches = [], []
    matched = set()
    for pattern, limit in budgets.items():
        hits = [k for k in metrics if fnmatch.fnmatchcase(k, pattern)]
        if not hits:
            breaches.append(f"{pattern}: budget set but not measured")
            rows.append({"metric": pattern, "value": None, "budget": limit,
                         "status": "missing"})
            continue
        for k in hits:
            matched.add(k)
            v = metrics[k]
            is_time = k.endswith("_ms") or k.endswith(".ms")
            eff = limit * tol if is_time else limit
            if is_time and not timing_gated:
                status = "info"
            elif v <= eff:
                status = "ok"
            else:
                status = "breach"
                breaches.append(f"{k}: {human(k, v)} > {human(k, eff)}"
                                f"{' (budget x tolerance ' + str(tol) + ')' if is_time else ''}")
            rows.append({"metric": k, "value": v, "budget": limit, "status": status})
    for k in sorted(set(metrics) - matched):
        rows.append({"metric": k, "value": metrics[k], "budget": None, "status": "unbudgeted"})

    report = {
        "sha": a.sha, "node": a.node, "job": a.job,
        "date": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "timing_gated": timing_gated, "timing_tolerance": tol,
        "ok": not breaches, "breaches": breaches, "metrics": rows,
    }
    os.makedirs(os.path.dirname(os.path.abspath(a.out)), exist_ok=True)
    with open(a.out, "w") as f:
        json.dump(report, f, indent=1)
        f.write("\n")

    if a.markdown:
        job = f"{a.job} ({a.node})" if a.job else a.node
        with open(a.markdown, "w") as f:
            f.write("| metric | current | budget | job |\n|---|---|---|---|\n")
            for r in rows:
                if r["budget"] is None:
                    continue
                f.write(f"| `{r['metric']}` | {human(r['metric'], r['value'])} | "
                        f"{human(r['metric'], r['budget'])} | {job} |\n")

    w = max(len(r["metric"]) for r in rows)
    for r in rows:
        print(f"{r['status']:<10} {r['metric']:<{w}} {human(r['metric'], r['value']):>12}"
              f"  budget {human(r['metric'], r['budget'])}")
    print(f"budgets: node {a.node}, timings {'gated' if timing_gated else 'not gated (info)'}"
          f"; wrote {a.out}")
    if breaches:
        print("BUDGET BREACH:", *breaches, sep="\n  ", file=sys.stderr)
        sys.exit(1)
    print("budgets: all within limits")


if __name__ == "__main__":
    main()
