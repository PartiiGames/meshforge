# SPDX-License-Identifier: MIT OR Apache-2.0
#
# UV unwrap quality comparison: the Blender side.
#
# Clean-room note: this file is our own code. It only drives Blender as an
# external program through its public Python API (bpy / bmesh). No Blender
# source code was read or copied to write it.
#
# Reads <dir>/inputs.json (written by `uv_quality --write-inputs`), unwraps
# every input with
#   smart_project : bpy.ops.uv.smart_project (angle limit 66 deg, the default)
#   angle_based   : seams from the smart_project islands, then
#                   bpy.ops.uv.unwrap(method='ANGLE_BASED') + bpy.ops.uv.pack_islands
#   min_stretch   : the same with method='MINIMUM_STRETCH' (when this Blender has it)
# and writes per-loop UVs (polygon loop order = the OBJ's corner order) and
# the op time to <dir>/blender_uvs.json. `uv_quality --blender` then measures
# them with the same code as meshforge's own result.
#
#   Blender -b -t 4 --factory-startup --python bench-blender/uv_quality.py -- \
#       --dir /tmp/uvq [--margin 0.005] [--repeat 3] [--methods smart_project]
#
# The body input is read from testdata as numbers only; nothing is rendered.

import argparse
import json
import math
import os
import statistics
import sys
import time

import bpy
import numpy as np


def parse_obj(path):
    pos, sizes, corners = [], [], []
    with open(path) as f:
        for line in f:
            t = line.split()
            if not t:
                continue
            if t[0] == "v":
                pos.append([float(x) for x in t[1:4]])
            elif t[0] == "f":
                idx = []
                for w in t[1:]:
                    i = int(w.split("/")[0])
                    idx.append(i - 1 if i > 0 else len(pos) + i)
                sizes.append(len(idx))
                corners.extend(idx)
    return pos, sizes, corners


def build_object(name, pos, sizes, corners):
    me = bpy.data.meshes.new(name)
    me.vertices.add(len(pos))
    me.vertices.foreach_set("co", np.asarray(pos, dtype=np.float32).ravel())
    me.loops.add(len(corners))
    me.loops.foreach_set("vertex_index", np.asarray(corners, dtype=np.int32))
    me.polygons.add(len(sizes))
    starts = np.zeros(len(sizes), dtype=np.int32)
    starts[1:] = np.cumsum(sizes)[:-1]
    me.polygons.foreach_set("loop_start", starts)
    me.update(calc_edges=True)
    if me.validate(verbose=False):
        raise RuntimeError("input %s failed validation" % name)
    obj = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(obj)
    for o in bpy.context.scene.objects:
        o.select_set(o is obj)
    bpy.context.view_layer.objects.active = obj
    return obj


def remove_object(obj):
    me = obj.data
    bpy.data.objects.remove(obj, do_unlink=True)
    if me is not None and me.users == 0:
        bpy.data.meshes.remove(me)


def filtered(op, **kw):
    props = op.get_rna_type().properties.keys()
    return {k: v for k, v in kw.items() if k in props}


def enter_edit_all():
    bpy.ops.object.mode_set(mode="EDIT")
    bpy.ops.mesh.select_mode(type="FACE")
    bpy.ops.mesh.select_all(action="SELECT")


def smart(margin):
    bpy.ops.uv.smart_project(**filtered(
        bpy.ops.uv.smart_project, angle_limit=math.radians(66.0), margin_method="FRACTION",
        island_margin=margin, area_weight=0.0, correct_aspect=True, scale_to_bounds=False))


def run(obj, method, margin):
    """Returns the timed milliseconds; leaves the object in object mode with UVs."""
    enter_edit_all()
    if method == "smart_project":
        t = time.perf_counter()
        smart(margin)
        dt = time.perf_counter() - t
    else:
        smart(margin)  # untimed: islands -> seams
        bpy.ops.uv.select_all(action="SELECT")
        bpy.ops.uv.seams_from_islands()
        bpy.ops.mesh.select_all(action="SELECT")
        m = {"angle_based": "ANGLE_BASED", "min_stretch": "MINIMUM_STRETCH"}[method]
        t = time.perf_counter()
        bpy.ops.uv.unwrap(**filtered(bpy.ops.uv.unwrap, method=m, fill_holes=True, correct_aspect=True,
                                     margin_method="FRACTION", margin=margin))
        bpy.ops.uv.select_all(action="SELECT")
        bpy.ops.uv.pack_islands(**filtered(bpy.ops.uv.pack_islands, rotate=True, scale=True,
                                           margin_method="FRACTION", margin=margin))
        dt = time.perf_counter() - t
    bpy.ops.object.mode_set(mode="OBJECT")
    return dt * 1000.0


def main():
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    ap = argparse.ArgumentParser(prog="uv_quality.py")
    ap.add_argument("--dir", required=True)
    ap.add_argument("--margin", type=float, default=0.005)
    ap.add_argument("--repeat", type=int, default=3)
    ap.add_argument("--only", default=None)
    ap.add_argument("--methods", default=None,
                    help="comma-separated subset of smart_project,angle_based,min_stretch")
    args = ap.parse_args(argv)
    with open(os.path.join(args.dir, "inputs.json")) as f:
        inputs = json.load(f)
    methods = ["smart_project", "angle_based"]
    if "MINIMUM_STRETCH" in [i.identifier for i in
                             bpy.ops.uv.unwrap.get_rna_type().properties["method"].enum_items]:
        methods.append("min_stretch")
    if args.methods:
        want = args.methods.split(",")
        methods = [m for m in methods if m in want]
    results = []
    for inp in inputs:
        if args.only and inp["name"] != args.only:
            continue
        pos, sizes, corners = parse_obj(inp["path"])
        for method in methods:
            times, uv = [], None
            for _ in range(max(1, args.repeat)):
                obj = build_object(inp["name"], pos, sizes, corners)
                times.append(run(obj, method, args.margin))
                me = obj.data
                buf = np.zeros(len(me.loops) * 2, dtype=np.float32)
                me.uv_layers.active.data.foreach_get("uv", buf)
                uv = buf
                remove_object(obj)
            print("%-20s %-14s median %9.1f ms" % (inp["name"], method, statistics.median(times)))
            results.append({"input": inp["name"], "method": method, "time_ms": statistics.median(times),
                            "times_ms": times, "uv": [round(float(x), 7) for x in uv]})
    out = {"blender_version": bpy.app.version_string, "threads": bpy.context.scene.render.threads,
           "margin": args.margin, "results": results}
    with open(os.path.join(args.dir, "blender_uvs.json"), "w") as f:
        json.dump(out, f)


if __name__ == "__main__":
    try:
        main()
    except Exception:
        import traceback
        traceback.print_exc()
        os._exit(1)
    sys.stdout.flush()
    os._exit(0)
