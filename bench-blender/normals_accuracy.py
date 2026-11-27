# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Accuracy of Blender's vertex normals against an f64 reference, on meshes
# written by meshforge's `normals_report` test (NORMALS_DUMP=<dir>), so both
# tools are measured on identical input with identical statistics.
#
# Clean-room note: our own code; it drives Blender only through its public
# Python API. No Blender source was read.
#
#   NORMALS_DUMP=/tmp/nd cargo test --release -p meshforge --lib normals_report -- --ignored --nocapture
#   blender -b --factory-startup --python normals_accuracy.py -- /tmp/nd/*.json
#
# Reference: angle-weighted normals (Thurmer & Wuthrich 1998) in float64,
# Newell face normals, corner angles by atan2(|a x b|, a . b). Per vertex,
# with a = reference sum and b = the tool's normal: error = angle(a, b);
# vertices with |a| < 1e-3 (isolated or cancelling) are skipped; the
# condition is sum(angles) / |a|, and "max/cond" is max(error / condition).

import json
import sys

import bpy
import numpy as np


def reference(pos, faces):
    acc = np.zeros((len(pos), 3))
    angsum = np.zeros(len(pos))
    by_size = {}
    for f in faces:
        by_size.setdefault(len(f), []).append(f)
    for k, fs in by_size.items():
        idx = np.asarray(fs, dtype=np.int64)  # [F, k]
        p = pos[idx]  # [F, k, 3]
        nxt = np.roll(p, -1, axis=1)
        n = np.stack([
            ((p[..., 1] - nxt[..., 1]) * (p[..., 2] + nxt[..., 2])).sum(1),
            ((p[..., 2] - nxt[..., 2]) * (p[..., 0] + nxt[..., 0])).sum(1),
            ((p[..., 0] - nxt[..., 0]) * (p[..., 1] + nxt[..., 1])).sum(1),
        ], axis=1)
        ln = np.linalg.norm(n, axis=1)
        ok = ln > 0
        n[ok] /= ln[ok, None]
        n[~ok] = 0
        a = nxt - p
        b = np.roll(p, 1, axis=1) - p
        ang = np.arctan2(np.linalg.norm(np.cross(a, b), axis=2), (a * b).sum(2))  # [F, k]
        ang[~ok] = 0
        for i in range(k):
            np.add.at(acc, idx[:, i], n * ang[:, i, None])
            np.add.at(angsum, idx[:, i], ang[:, i])
    return acc, angsum


def stats(acc, angsum, got):
    la = np.linalg.norm(acc, axis=1)
    m = la >= 1e-3
    a, b = acc[m], got[m].astype(np.float64)
    e = np.arctan2(np.linalg.norm(np.cross(a, b), axis=1), (a * b).sum(1))
    return e.max(), (e * la[m] / angsum[m]).max(), int((e > 1e-6).sum()), int(m.sum())


def main(paths):
    for path in paths:
        d = json.load(open(path))
        pos32 = np.asarray(d["positions"], dtype=np.float32).reshape(-1, 3)
        faces = d["faces"]
        me = bpy.data.meshes.new(d["name"])
        me.vertices.add(len(pos32))
        me.vertices.foreach_set("co", pos32.ravel())
        corners = np.fromiter((v for f in faces for v in f), dtype=np.int32)
        sizes = np.fromiter((len(f) for f in faces), dtype=np.int32)
        me.loops.add(len(corners))
        me.loops.foreach_set("vertex_index", corners)
        me.polygons.add(len(sizes))
        starts = np.zeros(len(sizes), dtype=np.int32)
        starts[1:] = np.cumsum(sizes)[:-1]
        me.polygons.foreach_set("loop_start", starts)
        me.update(calc_edges=True)
        got = np.empty(len(pos32) * 3, dtype=np.float32)
        me.vertex_normals.foreach_get("vector", got)
        got = got.reshape(-1, 3)
        acc, angsum = reference(pos32.astype(np.float64), faces)
        mx, mxc, over, n = stats(acc, angsum, got)
        print("%s\n  blender:  max %.2e rad, max/cond %.2e, %d of %d > 1e-6" % (d["name"], mx, mxc, over, n))
        bpy.data.meshes.remove(me)


if __name__ == "__main__":
    main(sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else [])
