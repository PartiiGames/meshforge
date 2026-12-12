# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Fits dv/dt = A - c·v (least squares on per-frame finite differences,
# frames 6 to the end) to the free-fall runs of bench-blender/airdrag.py
# (Blender) and of the debug test `airdrag_debug` (meshforge), and prints A
# (in units of |g|), c (1/s), the fit's RMS residual against the mean
# acceleration, the terminal speed A/c and the speed over the last second.
# README "Cloth air drag" has the result.
#   python3 airdrag_fit.py runs.jsonl...
import json, math, sys

G = 9.81
rows = [json.loads(l) for f in sys.argv[1:] for l in open(f)]
rows.sort(key=lambda r: (r["side"], r.get("q", 0), r.get("h", 0), r.get("a", 0), r.get("tilt", 0), r.get("air", r.get("damping", 0)), r.get("m", 0)))
print("%-9s %-40s %8s %8s %7s %9s %9s" % ("side", "run", "A/|g|", "c 1/s", "resid", "A/c m/s", "v_last"))
for r in rows:
    s = r["s"]; fps = r["fps"]
    v = [(s[i + 2] - s[i]) * fps / 2 for i in range(len(s) - 2)]
    a = [(v[i + 2] - v[i]) * fps / 2 for i in range(len(v) - 2)]
    vm = v[1:-1]
    xs, ys = vm[5:], a[5:]
    n = len(xs); mx = sum(xs) / n; my = sum(ys) / n
    sxx = sum((x - mx) ** 2 for x in xs); sxy = sum((x - mx) * (y - my) for x, y in zip(xs, ys))
    slope = sxy / sxx; c = -slope; A = my - slope * mx
    res = math.sqrt(sum((A - c * x - y) ** 2 for x, y in zip(xs, ys)) / n) / max(abs(my), 1e-9)
    k = int(fps)
    if r["side"] == "blender":
        run = "air %g m %g q %d h %g a %g tilt %g" % (r["air"], r["m"], r["q"], r["h"], r["a"], r["tilt"])
    else:
        run = "damping %g tilt %g" % (r["damping"], r.get("tilt", 0))
    print("%-9s %-40s %8.3f %8.3f %7.3f %9.3f %9.3f" % (
        r["side"], run, A / G, c, res, A / c if c > 1e-6 else float("inf"), (s[-1] - s[-1 - k]) * fps / k))
