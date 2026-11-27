#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Print a Markdown score-card from blender.json and meshforge.json of one node.

  compare.py bench-results/<node>/<date>            # dir holding both files
  compare.py --blender blender.json --meshforge meshforge.json [--stat median]

Speed-up = Blender time / meshforge time (above 1 means meshforge is faster).
Standard library only.
"""

import argparse
import json
import math
import os
import sys

COUNT_KEYS = ("verts", "edges", "faces")


def load(path):
    with open(path) as f:
        doc = json.load(f)
    if not str(doc.get("schema", "")).startswith("meshforge-bench-results/"):
        sys.exit("%s: not a meshforge-bench-results file" % path)
    return doc


def fmt_ms(v):
    if v is None:
        return "–"
    if v >= 100:
        return "%.0f" % v
    if v >= 10:
        return "%.1f" % v
    return "%.3f" % v


def counts_match(a, b, tol=None):
    """Exact match, or within the relative `count_tolerance` of the case
    (decimate: the two simplifiers stop a few triangles apart)."""
    if not a or not b:
        return None
    tol = tol or {}

    def ok(k):
        x, y = a.get(k), b.get(k)
        if k in tol and x is not None and y is not None:
            return abs(x - y) <= tol[k] * max(abs(x), abs(y), 1)
        return x == y
    return all(ok(k) for k in COUNT_KEYS)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("dir", nargs="?", help="directory with blender.json and meshforge.json")
    ap.add_argument("--blender")
    ap.add_argument("--meshforge")
    ap.add_argument("--stat", choices=("min", "median", "mean"), default="median")
    args = ap.parse_args(argv)

    bpath = args.blender or (args.dir and os.path.join(args.dir, "blender.json"))
    mpath = args.meshforge or (args.dir and os.path.join(args.dir, "meshforge.json"))
    if not bpath or not mpath:
        ap.error("give a directory, or both --blender and --meshforge")
    b, m = load(bpath), load(mpath)

    notes = []
    if b.get("node") != m.get("node"):
        notes.append("node differs: blender=%s meshforge=%s" % (b.get("node"), m.get("node")))
    if b.get("threads") != m.get("threads"):
        notes.append("threads differ: blender=%s meshforge=%s" % (b.get("threads"), m.get("threads")))
    if b.get("cases_sha256") and m.get("cases_sha256") and b["cases_sha256"] != m["cases_sha256"]:
        notes.append("cases.json differs between the two runs (sha256 mismatch)")

    bcases = {c["name"]: c for c in b.get("cases", [])}
    mcases = {c["name"]: c for c in m.get("cases", [])}
    names = list(bcases) + [n for n in mcases if n not in bcases]
    key = args.stat + "_ms"

    print("### meshforge vs Blender %s, node `%s`, %s threads (%s time)\n" % (
        b.get("tool_version", "?"), b.get("node", "?"), b.get("threads", "?"), args.stat))
    print("| case | ours ms | Blender ms | speed-up | output counts match | node | threads |")
    print("|---|---:|---:|---:|:---:|---|---:|")
    speedups = []
    mismatches = 0
    for n in names:
        bc, mc = bcases.get(n), mcases.get(n)
        bt = bc.get(key) if bc and bc.get("status") == "ok" else None
        mt = mc.get(key) if mc and mc.get("status") == "ok" else None
        tol = (bc or {}).get("count_tolerance") or (mc or {}).get("count_tolerance")
        cm = counts_match(bc and bc.get("output_counts"), mc and mc.get("output_counts"), tol)
        if cm is False:
            mismatches += 1
        if bt and mt:
            s = bt / mt
            if cm is False:
                sp = "(%.2fx)" % s  # not comparable: different output
            else:
                speedups.append(s)
                sp = "**%.2fx**" % s if s >= 2.0 else "%.2fx" % s
        else:
            sp = "–"
        cms = {True: "yes", False: "**no**", None: "–"}[cm]
        threads = (bc or mc).get("threads", b.get("threads"))
        print("| %s | %s | %s | %s | %s | %s | %s |" % (
            n, fmt_ms(mt), fmt_ms(bt), sp, cms, b.get("node", "?"), threads))

    print()
    if speedups:
        geo = math.exp(sum(math.log(s) for s in speedups) / len(speedups))
        print("Geometric-mean speed-up over %d cases: **%.2fx**; %d of %d at 2x or better." % (
            len(speedups), geo, sum(s >= 2.0 for s in speedups), len(speedups)))
    if mismatches:
        print("%d case(s) have different output counts; their speed-up is shown in brackets and left out of the mean." % mismatches)
    st = b.get("startup_ms")
    if st:
        print("Blender start-up (not included above): median %.0f ms." % st["median_ms"])
    for note in notes:
        print("WARNING: " + note)
    return 0


if __name__ == "__main__":
    sys.exit(main())
