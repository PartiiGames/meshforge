# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Reads the JSON lines of bench-blender/friction.py (Blender) and of the
# debug test `friction_debug` (meshforge, FRICTION_OUT) and prints, per
# side and friction setting, the speed over the last second at each angle,
# the same normalised by that side's frictionless slide at the same
# collision quality, and the breakaway angle (first angle sliding faster
# than 1 cm/s, linearly interpolated in speed between the grid angles). README "Cloth friction" has the result.
#   python3 friction_fit.py blender.jsonl... meshforge.jsonl...
import json, math, sys

STILL = 0.01
rows = [json.loads(l) for f in sys.argv[1:] for l in open(f)]


def key(r):
    # (side, friction, collision quality, vertex mass): runs at another
    # mass are their own rows, normalised by the frictionless slide at the
    # same quality and mass.
    if r["side"] == "blender":
        return ("blender", r["colfr"], r.get("cq", 2), r.get("m", 0.3))
    return ("meshforge", r["mu"], 0, 0)


def v_last(r):
    s = r["s"]
    k = int(r["fps"])
    return (s[-1] - s[-1 - k]) * r["fps"] / k


table = {}
for r in rows:
    table.setdefault(key(r), {})[r["theta"]] = v_last(r)
for side in ("blender", "meshforge"):
    keys = sorted(k for k in table if k[0] == side)
    if not keys:
        continue
    angles = sorted({a for k in keys for a in table[k] if a >= 0})
    print("%s: speed over the last second (m/s), 4 decimals; over the frictionless slide of the same "
          "quality and mass, 3 decimals; rows marked raw have speeds only" % side)
    print("%-25s %s  breakaway" % ("setting", " ".join("%8g" % a for a in angles)))
    for k in keys:
        t = table[k]
        # The frictionless slide of the same side and collision quality.
        base = table.get((side, 0.0, k[2], k[3]))
        cells = []
        for a in angles:
            if a not in t:
                cells.append("%8s" % "-")
            elif base and a in base and base[a] > STILL and k[1] != 0:
                cells.append("%8.3f" % (t[a] / base[a]))
            else:
                cells.append("%8.4f" % t[a])
        brk = None
        prev = None
        for a in angles:
            if a in t:
                if t[a] >= STILL:
                    if prev is None:
                        brk = a
                    else:
                        pa, pv = prev
                        brk = pa + (a - pa) * (STILL - pv) / (t[a] - pv)
                    break
                prev = (a, t[a])
        label = ("colfr %g cq %d m %g" % (k[1], k[2], k[3])) if side == "blender" else ("mu %g" % k[1])
        if base is None or k[1] == 0:
            # No frictionless run at this quality and mass (or this is it):
            # every cell is a speed in m/s, not a ratio.
            label += " raw"
        print("%-25s %s  %s" % (label, " ".join(cells),
                                "-" if brk is None else "%.2f deg (tan %.4f)" % (brk, math.tan(math.radians(brk)))))
    if -1 in table[keys[0]]:
        print("free fall (no collider), speed over the last second: %.3f m/s" % table[keys[0]][-1])
    print()
