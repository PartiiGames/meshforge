#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Table of a goal-5 pass: checks + council scores.

usage: tally.py --root ROOT --key KEY.json --scores SCORES.jsonl [--agents AGENTS.jsonl]
SCORES.jsonl: one line per judge answer: {"id": <judge folder id>, "judge": 1..3, "answer": {...}}.
AGENTS.jsonl (optional): {"asset", "tokens", "tool_uses", "duration_s"} from the agent runs.
Prints a markdown table; the median is over the three judges' overall scores.
"""
import argparse, json, pathlib, statistics


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--root", required=True); ap.add_argument("--key", required=True); ap.add_argument("--scores", required=True)
    ap.add_argument("--agents")
    a = ap.parse_args()
    key = json.loads(pathlib.Path(a.key).read_text())
    by = {}
    for l in pathlib.Path(a.scores).read_text().splitlines():
        if l.strip():
            s = json.loads(l)
            by.setdefault(key[s["id"]], []).append(s)
    ag = {}
    if a.agents and pathlib.Path(a.agents).exists():
        for l in pathlib.Path(a.agents).read_text().splitlines():
            if l.strip():
                r = json.loads(l); ag[r["asset"]] = r
    print("| asset | mf calls (failed) | agent tool uses | agent tokens | wall s | tris / budget | shells | closed/valid | judges | median | top critique |")
    print("|---|---|---|---|---|---|---|---|---|---|---|")
    meds = []
    for asset in sorted(set(by) | set(ag)):
        c = json.loads((pathlib.Path(a.root) / "runs" / asset / "check.json").read_text())
        g = c.get("glb") or {}
        js = sorted(by.get(asset, []), key=lambda s: s["judge"])
        sc = [s["answer"]["score"] for s in js]
        med = statistics.median(sc) if sc else None
        if med is not None:
            meds.append(med)
        low = min(js, key=lambda s: s["answer"]["score"])["answer"]["critique"] if js else ""
        r = ag.get(asset, {})
        print(f"| {asset} | {c['calls']['total']} ({c['calls']['failed']}) | {r.get('tool_uses', '')} | {r.get('tokens', '')} | "
              f"{r.get('duration_s', '')} | {g.get('triangles', '-')} / {c.get('budget')} | {g.get('shells', '-')} | "
              f"{'yes' if g.get('closed_valid') else 'no'} ({g.get('open_shells', '-')} open, {g.get('inside_out_shells', '-')} inside-out) | "
              f"{' / '.join(map(str, sc))} | {med} | {low} |")
    if meds:
        print(f"\nassets at median >= 8: {sum(m >= 8 for m in meds)} / {len(meds)}")


if __name__ == "__main__":
    main()
