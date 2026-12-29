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
# fit: with u = a->0 and v = 0->b, a handle lies along u/|u| + v/|v|, and its
# length is its own side's |u| or |v| over one constant k, unless the other
# side is much shorter: then it is c times that side's length over k. Prints
# k, c and where one rule takes over from the other.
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
    pairs = [[[rng.uniform(-4, 4) for _ in range(3)] for _ in range(2)] for _ in range(500)]
    # One side 3 to 7 times and 10 to 1000 times as long, then two points
    # in one place.
    for i in range(400):
        a, b = pairs[i]
        k = 3 + i / 50 if i < 200 else 10 ** (1 + (i - 200) / 100)
        k *= math.dist(a, (0, 0, 0)) / math.dist(b, (0, 0, 0))
        pairs.append([a, [x * k for x in b]][:: 1 if i % 2 else -1])
    pairs += [[[0, 0, 0], [1, 2, 3]], [[1, 2, 3], [0, 0, 0]], [[0, 0, 0], [0, 0, 0]]]
    for a, b in pairs:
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
    k, far, off = [], [], 0.0
    for a, b, left, right in d["rows"]:
        la, lb = size(a), size(b)
        if la * lb == 0:
            print(f"two points in one place: a {a} b {b} left {left} right {right}")
            continue
        bis = [y / lb - x / la for x, y in zip(a, b)]
        for h, own, other, sign in ((left, la, lb, -1), (right, lb, la, 1)):
            (far if own > 6 * other else k).append((own / other, own / size(h), other / size(h)))
            dirs = [sign * x / size(h) - y / size(bis) for x, y in zip(h, bis)]
            off = max(off, size(dirs))
    near = [x[1] for x in k if x[0] < 4]
    m, se = statistics.mean(near), statistics.stdev(near) / math.sqrt(len(near))
    print(f"Blender {d['blender']}: {len(near)} handles with their own side under 4 x the other")
    print(f"k = {m:.9f} +- {se:.1e} (mean, standard error), {min(near):.8f} to {max(near):.8f}")
    c = [m / x[2] for x in far]
    print(f"{len(c)} with it over 6 x: c = {statistics.mean(c):.8f}, {min(c):.7f} to {max(c):.7f}")
    worst = max(abs(own_k / max(1, ratio / 5) / m - 1) for ratio, own_k, _ in k + far)
    print(f"length = min(own, 5 x other) / k holds for all {len(k) + len(far)} within {worst:.1e}")
    print(f"largest distance from the bisector's direction {off:.1e}")
    # Blender works in single precision, whose step at k is 2.4e-7: the
    # output cannot tell k from any number closer than that.
    digits = next(n for n in range(1, 10) if abs(round(m, n) - m) <= 2.4e-7)
    print(f"shortest decimal within one single-precision step of k: {round(m, digits)}")


if __name__ == "__main__":
    args = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else sys.argv[1:]
    record(args[1]) if args[0] == "record" else fit(args[0])
