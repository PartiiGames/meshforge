#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Prints every task's (and every step's) "Checked limits:" sentence, as the agents see it."""
import glob, json, os, re
H = os.path.dirname(os.path.abspath(__file__))
for f in sorted(glob.glob(os.path.join(H, "tasks", "*.json"))) + sorted(glob.glob(os.path.join(H, "tasks_ms", "ms_*.json"))):
    t = json.load(open(f))
    for k, p in ([(0, t["prompt"])] if "prompt" in t else [(i + 1, s["prompt"]) for i, s in enumerate(t["steps"])]):
        m = re.search(r"Checked limits:[^\n]*", p)
        print(f"{t['id']}{' step %d' % k if k else ''}: {m.group(0) if m else 'MISSING'}")
