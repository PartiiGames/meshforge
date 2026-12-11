# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Fits v(t) = a/d (1 - exp(-d t)) to the "MEMB fall" lines of membrane.py
# (per preset, mass and quality): the damping rate d (1/s) and the start
# acceleration a. README "Cloth presets".
#   python3 fall_fit.py blender.log
import re, sys
import numpy as np

rows = {}
for line in open(sys.argv[1]):
    m = re.search(r"MEMB fall .* mass (\S+) q (\d+) preset (\S+) t (\S+) speed (\S+)", line)
    if m:
        rows.setdefault((m.group(3), float(m.group(1)), int(m.group(2))), []).append(
            (float(m.group(4)), float(m.group(5))))
for (preset, mass, q), pts in rows.items():
    t, v = np.array(pts).T
    best = None
    for d in np.linspace(0.005, 5, 5000):
        basis = (1 - np.exp(-d * t)) / d
        a = (basis @ v) / (basis @ basis)
        e = ((a * basis - v) ** 2).mean()
        if best is None or e < best[0]:
            best = (e, d, a)
    e, d, a = best
    print("%-7s mass %-5g q %2d  d %.3f /s  a %.2f m/s^2 (%.3f g)  rms %.4f m/s  d*mass %.3f" % (
        preset, mass, q, d, a, a / 9.81, e ** 0.5, d * mass))
