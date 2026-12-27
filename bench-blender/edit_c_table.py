#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Edit-mode rows (wave 6, and the board's) with what a call costs before its own work.

    edit_c_table.py DIR      DIR/r<round>/<case>/{meshforge,blender}.json

Per case, medians over the rounds of: our operator, our JSON command, the
Blender operator, and Blender's zero-effect call on the same mesh (the same
operator with nothing, or next to nothing, to do). Nothing is subtracted.
"""
import glob
import json
import os
import statistics
import sys


def row(path, name):
    d = json.load(open(path))
    return next(c for c in d.get("cases", d.get("results", [])) if c.get("name") == name)


def main(root):
    names = []
    for p in sorted(glob.glob(os.path.join(root, "r1", "*", "blender.json")), key=os.path.getmtime):
        names.append(os.path.basename(os.path.dirname(p)))
    print("| case | ours ms | ours through JSON ms | Blender ms | Blender zero-effect call ms | Blender / ours | Blender / ours through JSON |")
    print("|---|---|---|---|---|---|---|")
    bad = 0
    for n in names:
        v = {k: [] for k in ("ours", "json", "bl", "zero")}
        notes = set()
        for r in sorted(glob.glob(os.path.join(root, "r*", n))):
            a, b = row(os.path.join(r, "meshforge.json"), n), row(os.path.join(r, "blender.json"), n)
            if "median_ms" not in a or "median_ms" not in b or "json" not in a or "zero_effect" not in b:
                bad = 1
                print("incomplete: %s: %s %s" % (r, a.get("error"), b.get("error")))
                continue
            v["ours"].append(a["median_ms"])
            v["json"].append(a["json"]["median_ms"])
            v["bl"].append(b["median_ms"])
            v["zero"].append(b["zero_effect"]["median_ms"])
            notes.add("zero: %s, returned %s" % (b["zero_effect"]["what"], b["zero_effect"].get("result")))
            d = a["json"].get("output_differs")
            notes.add("JSON result against the library's, largest difference: %s" % (d,))
            if b["zero_effect"].get("own_corners_changed"):
                bad = 1
                print("zero-effect call changed the mesh: %s: %s corners" % (n, b["zero_effect"]["own_corners_changed"]))
            if a["json"]["output_counts"] != a["output_counts"]:
                bad = 1
                print("counts through JSON differ: %s: %s, %s" % (n, a["json"]["output_counts"], a["output_counts"]))
        if v["ours"]:
            o, j, b, z = (statistics.median(v[k]) for k in ("ours", "json", "bl", "zero"))
            print("| `%s` | %.2f | %.2f | %.1f | %.1f | %.1fx | %.1fx |" % (n, o, j, b, z, b / o, b / j))
        for x in sorted(notes):
            sys.stderr.write("NOTE %s | %s\n" % (n, x))
    return bad


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))
