# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Writes testdata/blender/curve_fixtures.json: curve_create / curve_to_mesh /
# curve_deform JSON and the vertex positions headless Blender gives for it
# (curve_bench's mapping). crates/meshforge/tests/curve_blender.rs checks
# meshforge against them.
#
#   blender -b --factory-startup --python bench-blender/curve_fixtures.py -- OUT.json
#
# Clean-room note: our own code, driving Blender only through its public
# Python API. Only Blender's output positions are recorded.

import json
import os
import sys

import bpy
import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import curve_bench  # noqa: E402

A = [[0, 0, 0], [1, 2, 0.5], [3, 1, 2], [4, -1, 1], [2, -2, -1]]
FLAT = [[0, 0, 0], [3, 0, 0], [3, 2, 0], [1, 3, 0]]


def sp(points, **kw):
    kw.setdefault("resolution", 5)
    return dict(points=points, **kw)


def one(points, twist="minimum", flat=False, **kw):
    return {"splines": [sp(points, **kw)], "twist": twist, "flat": flat}


def shapes():
    """(name, curve, curve_to_mesh options, taper)."""
    tube = {"bevel_depth": 0.1, "bevel_resolution": 2}
    slab = {"bevel_depth": 0.05, "bevel_resolution": 1, "extrude": 0.2}
    tilt = dict(tilt_deg=[0, 30, -45, 90, 10], radius=[1, 0.5, 1.5, 0.8, 1.2])
    out = []
    for kind in ["bezier", "poly", "nurbs"]:
        for cyc in [False, True]:
            for tw in ["minimum", "z_up"]:
                out.append(("%s cyclic %d %s" % (kind, cyc, tw),
                            one(A, tw, type=kind, cyclic=cyc, **tilt), slab, None))
    out += [
        ("handles", one(A, handles=["auto", "vector", "auto", "auto", "vector"],
                        handles_right=["auto", "auto", "vector", "auto", "auto"]), tube, None),
        ("free handles", one(A[:3], left=[[-1, 0, 0], [0, 2, 1], [3, 0, 2]],
                             right=[[1, 0, 1], [2, 2.5, 0], [3, 2, 2]]), tube, None),
        ("nurbs no endpoint", one(A, type="nurbs", endpoint=False), tube, None),
        ("nurbs order 3 weights", one(A, type="nurbs", order=3, weights=[1, 3, 0.5, 2, 1], **tilt), slab, None),
        ("nurbs order 5 weights cyclic", one(A, type="nurbs", order=5, cyclic=True,
                                             weights=[1, 3, 0.5, 2, 1], **tilt), slab, None),
        ("nurbs order 6 on 5 points", one(A, type="nurbs", order=6), tube, None),
        ("ribbon", one(A), {"extrude": 0.2, "caps": False}, None),
        ("profile", one(A, **tilt), {"profile": [[-0.2, 0], [0.1, 0], [0.1, 0.3]]}, None),
        ("taper", one([[i, 0, 0.1 * i] for i in range(6)], type="poly"), tube,
         {"splines": [{"type": "poly", "points": [[0, 1, 0], [2, 0.2, 0]]}]}),
        ("flat open", one(FLAT, flat=True, type="poly"), dict(slab, fill="none"), None),
        ("flat plate", {"flat": True, "splines": [
            sp(FLAT, cyclic=True), sp([[1, 0.6, 0], [2, 0.6, 0], [2, 1.4, 0]], type="poly", cyclic=True)]},
         dict(slab, extrude=0.3), None),
        ("flat plate offset", {"flat": True, "splines": [sp(FLAT, type="poly", cyclic=True)]},
         {"extrude": 0.1, "offset": 0.1}, None),
        ("flat face", {"flat": True, "splines": [sp(FLAT, cyclic=True)]}, {}, None),
    ]
    return out


def deforms():
    """(curve, curve_deform JSON) on the box grid of points below."""
    tilt = dict(tilt_deg=[0, 30, -45, 90, 10], radius=[1, 0.5, 1.5, 0.8, 1.2])
    out = []
    for kind in ["bezier", "poly", "nurbs"]:
        for cyc in [False, True]:
            for tw in ["minimum", "z_up"]:
                out.append((one(A, tw, type=kind, cyclic=cyc, **tilt), {}))
    for ax in ["x", "y", "z", "-x", "-y", "-z"]:
        out.append((one(A), {"axis": ax}))
        out.append((one(A), {"axis": ax, "bounds": True}))
        out.append((one(A), {"axis": ax, "bounds": True, "stretch": True}))
        out.append((one(A), {"axis": ax, "stretch": True}))
    out.append((one(A, **tilt), {"radius": False}))
    out.append((one(FLAT, flat=True), {}))
    return out


def points():
    t = np.linspace(-0.7, 6.3, 29)
    return [[float(x), y, z] for x in t for y, z in ((0.1, 0.0), (0.3, 0.2), (-0.2, 0.4), (0.0, -0.3))]


def r9(v):
    return [[float("%.9g" % x) for x in p] for p in v]


def evaluated(ob):
    dg = bpy.context.evaluated_depsgraph_get()
    dg.update()
    ev = ob.evaluated_get(dg)
    me = ev.to_mesh()
    co = r9([tuple(v.co) for v in me.vertices])
    n = len(me.polygons)
    ev.to_mesh_clear()
    return co, n


def main():
    path = sys.argv[sys.argv.index("--") + 1]
    out = {"blender": bpy.app.version_string, "shapes": [], "deforms": [], "points": points()}
    for name, spec, o, taper in shapes():
        ob = curve_bench.make_curve("c", spec)
        curve_bench.apply_shape(ob, o, taper)
        co, faces = evaluated(ob)
        curve_bench.remove(ob)
        row = {"name": name, "curve": spec, "mesh": o, "positions": co, "faces": faces}
        if taper:
            row["taper"] = taper
        out["shapes"].append(row)
    for spec, w in deforms():
        # The points turned so that their long side lies along the axis.
        k = "xyz".index(w.get("axis", "x")[-1])
        co = [[p[(i - k) % 3] for i in range(3)] for p in points()]
        me = bpy.data.meshes.new("m")
        me.from_pydata([tuple(p) for p in co], [], [])
        ob = bpy.data.objects.new("m", me)
        bpy.context.scene.collection.objects.link(ob)
        cu = curve_bench.apply_curve_modifier(ob, w, spec)
        res, _ = evaluated(ob)
        out["deforms"].append({"curve": spec, "modifier": w, "blender": res})
        bpy.data.objects.remove(ob)
        curve_bench.remove(cu)
    os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
    with open(path, "w") as f:
        json.dump(out, f, separators=(",", ":"))
        f.write("\n")
    print("wrote %d shapes, %d deforms to %s" % (len(out["shapes"]), len(out["deforms"]), path))


main()
