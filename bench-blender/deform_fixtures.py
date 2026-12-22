# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Writes testdata/blender/deform_fixtures.json: small meshes, meshforge
# deform modifier JSON (simple_deform, lattice, wave) and the vertex
# positions headless Blender gives for the same modifier (deform_bench's
# apply_wire). crates/meshforge/tests/deform_blender.rs checks meshforge's
# modifiers against them.
#
#   blender -b --factory-startup --python bench-blender/deform_fixtures.py -- OUT.json
#
# Clean-room note: our own code, driving Blender only through its public
# Python API. Only Blender's output positions are recorded.

import json
import os
import sys

import bpy
import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import deform_bench  # noqa: E402


def gen_uv_sphere(segments, rings, radius=1.0):
    # Same layout as blender_bench.gen_uv_sphere (pole, rings, pole).
    s, r = segments, rings
    k = np.arange(1, r)
    theta = np.pi * k / r
    phi = 2.0 * np.pi * np.arange(s) / s
    T, P = np.meshgrid(theta, phi, indexing="ij")
    ring = np.stack([np.sin(T) * np.cos(P), np.sin(T) * np.sin(P), np.cos(T)], axis=-1).reshape(-1, 3)
    pos = np.vstack([[0.0, 0.0, 1.0], ring, [0.0, 0.0, -1.0]]) * radius
    south = 1 + s * (r - 1)

    def rv(kk, jj):
        return 1 + (kk - 1) * s + (jj % s)

    faces = []
    for j in range(s):
        faces.append([0, rv(1, j), rv(1, j + 1)])
    for kk in range(1, r - 1):
        for j in range(s):
            faces.append([rv(kk, j), rv(kk + 1, j), rv(kk + 1, j + 1), rv(kk, j + 1)])
    for j in range(s):
        faces.append([south, rv(r - 1, j + 1), rv(r - 1, j)])
    return pos, faces


def gen_grid(n, size):
    t = np.linspace(-size / 2, size / 2, n + 1)
    X, Y = np.meshgrid(t, t)
    pos = np.stack([X.ravel(), Y.ravel(), np.zeros(X.size)], 1)
    faces = []
    for j in range(n):
        for i in range(n):
            v = j * (n + 1) + i
            faces.append([v, v + 1, v + 1 + n + 1, v + n + 1])
    return pos, faces


def bar():
    pos, sizes, corners = deform_bench.gen_bar(2, 8, length=3.0, half=0.3)
    faces, c = [], 0
    for s in sizes:
        faces.append([int(x) for x in corners[c:c + s]])
        c += s
    # Shift it off the origin so the origin's role shows.
    return pos + np.array([0.1, -0.2, 0.7]), faces


MESHES = {
    "bar": bar(),
    "sphere": gen_uv_sphere(12, 7),
    "grid": gen_grid(16, 4.0),
}


def cases():
    out = []
    for mode in ["twist", "bend", "taper", "stretch"]:
        key = "angle_deg" if mode in ("twist", "bend") else "factor"
        val = 70.0 if key == "angle_deg" else 0.6
        for axis in ["x", "y", "z"]:
            out.append(("bar", {"type": "simple_deform", "mode": mode, "axis": axis, key: val}))
        out.append(("bar", {"type": "simple_deform", "mode": mode, "axis": "z", key: -val,
                            "limits": [0.2, 0.7]}))
        out.append(("bar", {"type": "simple_deform", "mode": mode, "axis": "y", key: val,
                            "limits": [0.1, 0.9], "origin": [0.3, -0.1, 0.4],
                            "origin_rotate_deg": [20, -35, 50]}))
        out.append(("sphere", {"type": "simple_deform", "mode": mode}))
    for mode in ["taper", "stretch"]:
        out.append(("bar", {"type": "simple_deform", "mode": mode, "axis": "z", "factor": 0.5,
                            "lock": ["x"]}))
        out.append(("bar", {"type": "simple_deform", "mode": mode, "axis": "x", "factor": 0.5,
                            "lock": ["y", "x"], "origin": [0.2, 0.1, 0.3],
                            "origin_rotate_deg": [0, 30, 0]}))
    pts = [{"index": [1, 1, 3], "offset": [0.0, 0.0, 0.4]},
           {"index": [0, 2, 1], "offset": [-0.3, 0.1, 0.0]},
           {"index": [3, 3, 0], "position": [1.4, 1.2, -1.3]},
           {"index": [2, 0, 2], "offset": [0.05, -0.25, 0.1]}]
    for it in ["bspline", "linear", "catmull_rom", "cardinal"]:
        out.append(("sphere", {"type": "lattice", "resolution": [4, 4, 4], "interpolation": it,
                               "points": pts}))
        out.append(("bar", {"type": "lattice", "resolution": [2, 3, 5], "interpolation": it,
                            "bounds_min": [-0.2, -0.3, 0.0], "bounds_max": [0.3, 0.2, 1.5],
                            "points": [{"index": [1, 2, 4], "offset": [0.2, 0.0, 0.3]},
                                       {"index": [0, 0, 0], "offset": [0.0, -0.2, -0.1]},
                                       {"index": [1, 1, 2], "position": [0.4, 0.0, 0.8]}]}))
    out.append(("sphere", {"type": "lattice", "resolution": [3, 3, 3], "strength": 0.5,
                           "points": [{"index": [2, 1, 1], "offset": [0.5, 0.0, 0.0]}]}))
    # The flat grid (no extent along z): the middle-layer rule.
    out.append(("grid", {"type": "lattice", "resolution": [3, 4, 3],
                         "points": [{"index": [1, 1, 1], "offset": [0.3, 0.2, 0.4]},
                                    {"index": [2, 3, 0], "offset": [0.0, -0.3, 0.2]},
                                    {"index": [0, 2, 2], "offset": [0.2, 0.0, -0.5]}]}))
    out.append(("grid", {"type": "wave", "time": 5}))
    out.append(("grid", {"type": "wave", "time": 7.5, "height": 0.3, "width": 0.6,
                         "narrowness": 3.0, "speed": -0.05, "start": [0.4, -0.3],
                         "cyclic": False}))
    out.append(("grid", {"type": "wave", "time": 9, "width": 0.7, "motion_y": False,
                         "time_offset": 2}))
    out.append(("grid", {"type": "wave", "time": 4, "width": 0.7, "motion_x": False,
                         "falloff_radius": 1.5}))
    out.append(("grid", {"type": "wave", "time": 4, "motion_x": False, "motion_y": False}))
    out.append(("grid", {"type": "wave", "time": 8, "lifetime": 5, "damping_time": 4,
                         "time_offset": 1, "speed": 0.1}))
    out.append(("sphere", {"type": "wave", "time": 4, "width": 0.7, "speed": 0.1,
                           "along_normals": True, "normal_axes": ["x", "y"]}))
    out.append(("sphere", {"type": "wave", "time": 3, "width": 0.5, "speed": 0.1,
                           "along_normals": True}))
    return out


def run(name, w):
    pos, faces = MESHES[name]
    me = bpy.data.meshes.new("m")
    me.from_pydata([tuple(map(float, p)) for p in pos], [], faces)
    me.update()
    obj = bpy.data.objects.new("o", me)
    bpy.context.scene.collection.objects.link(obj)
    helpers = deform_bench.apply_wire(obj, w)
    dg = bpy.context.evaluated_depsgraph_get()
    ev = obj.evaluated_get(dg)
    em = ev.to_mesh()
    # f32 values; 9 significant digits round-trip them exactly.
    co = [[float("%.9g" % x) for x in v.co] for v in em.vertices]
    ev.to_mesh_clear()
    bpy.data.objects.remove(obj)
    for h in helpers:
        bpy.data.objects.remove(h)
    bpy.context.scene.frame_set(0)
    return co


def main():
    path = sys.argv[sys.argv.index("--") + 1]
    meshes = {k: {"positions": [[float("%.9g" % np.float32(x)) for x in p] for p in v[0]],
                  "faces": [[int(i) for i in f] for f in v[1]]}
              for k, v in MESHES.items()}
    out = {"blender": bpy.app.version_string, "meshes": meshes, "cases": []}
    for name, w in cases():
        out["cases"].append({"mesh": name, "modifier": w, "blender": run(name, w)})
    os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
    with open(path, "w") as f:
        json.dump(out, f, separators=(",", ":"))
        f.write("\n")
    print("wrote %d cases to %s" % (len(out["cases"]), path))


main()
