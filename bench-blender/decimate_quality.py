# SPDX-License-Identifier: MIT OR Apache-2.0
"""Blender side of the decimation quality comparison (decimate-quality).

Runs inside Blender, always headless:

  Blender -b --factory-startup -t 4 --python decimate_quality.py -- \
      --in input.glb --out output.glb --object body --ratio 0.5

Imports a .glb (vertices merged, so UV seams are corner data, not open
borders), applies a Decimate modifier (Collapse, triangulated result, no
symmetry) to one mesh object, exports every object back to a .glb and prints a
`RESULT {json}` line with the triangle count and the modifier-apply time.

Our own script; it only calls Blender's public Python API.
"""

import json
import os
import sys
import time

import bpy


def args():
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    out = {"object": None, "ratio": 0.5}
    i = 0
    while i < len(argv):
        k = argv[i]
        v = argv[i + 1]
        if k == "--in":
            out["in"] = v
        elif k == "--out":
            out["out"] = v
        elif k == "--object":
            out["object"] = v
        elif k == "--ratio":
            out["ratio"] = float(v)
        else:
            raise SystemExit("unknown argument %s" % k)
        i += 2
    return out


def main():
    a = args()
    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.ops.import_scene.gltf(filepath=a["in"], merge_vertices=True)
    meshes = [o for o in bpy.data.objects if o.type == "MESH"]
    obj = None
    for o in meshes:
        if a["object"] in (o.name, o.data.name):
            obj = o
    if obj is None:
        if len(meshes) != 1:
            raise SystemExit("object %r not found among %s" % (a["object"], [o.name for o in meshes]))
        obj = meshes[0]
    bpy.ops.object.select_all(action="DESELECT")
    obj.select_set(True)
    bpy.context.view_layer.objects.active = obj
    tris_in = sum(len(p.vertices) - 2 for p in obj.data.polygons)
    m = obj.modifiers.new("decimate", "DECIMATE")
    m.decimate_type = "COLLAPSE"
    m.ratio = a["ratio"]
    m.use_collapse_triangulate = True
    m.use_symmetry = False
    t = time.perf_counter()
    bpy.ops.object.modifier_apply(modifier=m.name)
    dt = (time.perf_counter() - t) * 1000.0
    tris_out = sum(len(p.vertices) - 2 for p in obj.data.polygons)
    bpy.ops.export_scene.gltf(
        filepath=a["out"], export_format="GLB", export_skins=True, export_normals=True,
        export_texcoords=True, export_materials="NONE", export_animations=False,
        export_morph=False, export_yup=True, export_apply=False, use_selection=False)
    print("RESULT " + json.dumps({"object": obj.name, "triangles_in": tris_in,
                                  "triangles_out": tris_out, "apply_ms": dt}))


if __name__ == "__main__":
    try:
        main()
        code = 0
    except BaseException as e:  # report and exit non-zero
        import traceback
        traceback.print_exc()
        code = 1
    sys.stdout.flush()
    os._exit(code)
