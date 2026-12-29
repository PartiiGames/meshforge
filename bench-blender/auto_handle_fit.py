# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Where AUTO_LEN (crates/meshforge/src/curve/sample.rs) comes from: the length
# of Blender's automatic Bezier handles, measured on its output.
#
#   blender -b --factory-startup --python-exit-code 1 \
#     --python auto_handle_fit.py -- record auto_handles.json
#   python3 auto_handle_fit.py auto_handles.json
#
# record: random points a, 0, b joined by a Bezier spline with automatic
# handles; writes a, b and the two handles of the middle point as Blender's
# Python API returns them. The middle point is the origin, so a handle's
# coordinates carry single-precision rounding of their own size only.
# fit: with u = a->0 and v = 0->b, a handle lies along u/|u| + v/|v|, and
# |u| / |left| = |v| / |right| = k for one k. Prints k over all handles.
#
# Clean-room note: our own code; it drives Blender only through its public
# Python API. No Blender source code was read or copied.

import json
import math
import random
import statistics
import sys


def record(path):
    import bpy

    rng, rows = random.Random(7), []
    for _ in range(500):
        a, b = ([rng.uniform(-4, 4) for _ in range(3)] for _ in range(2))
        cu = bpy.data.curves.new("c", "CURVE")
        cu.dimensions = "3D"
        sp = cu.splines.new("BEZIER")
        sp.bezier_points.add(2)
        for p, co in zip(sp.bezier_points, (a, (0, 0, 0), b)):
            p.co = co
            p.handle_left_type = p.handle_right_type = "AUTO"
        bpy.context.collection.objects.link(bpy.data.objects.new("c", cu))
        bpy.context.view_layer.update()
        q = sp.bezier_points
        rows.append([list(x) for x in (q[0].co, q[2].co, q[1].handle_left, q[1].handle_right)])
    with open(path, "w") as f:
        json.dump({"blender": bpy.app.version_string, "rows": rows}, f)


def fit(path):
    d = json.load(open(path))
    size = lambda x: math.sqrt(sum(c * c for c in x))
    k, off = [], 0.0
    for a, b, left, right in d["rows"]:
        la, lb = size(a), size(b)
        bis = [y / lb - x / la for x, y in zip(a, b)]
        for h, l, s in ((left, la, -1), (right, lb, 1)):
            k.append(l / size(h))
            dirs = [s * x / size(h) - y / size(bis) for x, y in zip(h, bis)]
            off = max(off, size(dirs))
    k.sort()
    m, se = statistics.mean(k), statistics.stdev(k) / math.sqrt(len(k))
    print(f"Blender {d['blender']}: {len(k)} handles, k = {m:.9f} +- {se:.1e} (mean, standard error)")
    print(f"smallest {k[0]:.8f}, median {statistics.median(k):.8f}, largest {k[-1]:.8f}")
    print(f"largest distance from the bisector's direction {off:.1e}")
    # Blender works in single precision, whose step at k is 2.4e-7: the
    # output cannot tell k from any number closer than that.
    digits = next(n for n in range(1, 10) if abs(round(m, n) - m) <= 2.4e-7)
    print(f"shortest decimal within one single-precision step of the mean: {round(m, digits)}")


if __name__ == "__main__":
    args = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else sys.argv[1:]
    record(args[1]) if args[0] == "record" else fit(args[0])
