# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Blender's automatic weights ("With Automatic Weights", bone heat) on a
# skinned glTF body, for the meshforge weight comparison (column C).
# Black-box use of Blender's Python API only.
#
#   blender -b --factory-startup --python bench-blender/auto_weights_dump.py -- IN.glb OUT.json
#
# The body is imported as it is (skin and fused base layer: the same input
# meshforge's auto_weights gets), its weights and armature modifier are
# removed, and it is parented to its armature with automatic weights. Only
# the glTF skin's joints deform (sockets and other helper nodes do not).
# OUT.json: per Blender vertex its position in glTF coordinates (Y up) and
# its weights by joint name, the Blender version, the wall time of the
# parenting step, and the warnings Blender printed (for example "Bone Heat
# Weighting: failed to find solution for one or more bones").
import json
import os
import sys
import time

import bpy


def main():
    argv = sys.argv[sys.argv.index("--") + 1:]
    src, out = argv[0], argv[1]
    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.ops.import_scene.gltf(filepath=src)
    meshes = [o for o in bpy.context.scene.objects if o.type == "MESH"]
    arms = [o for o in bpy.context.scene.objects if o.type == "ARMATURE"]
    if not meshes or len(arms) != 1:
        raise SystemExit("expected a mesh and one armature, got %d / %d" % (len(meshes), len(arms)))
    # The body is the largest mesh (the importer may add bone-shape meshes).
    mesh, arm = max(meshes, key=lambda o: len(o.data.vertices)), arms[0]
    print("meshes: %s; using %s" % ([(o.name, len(o.data.vertices)) for o in meshes], mesh.name))

    # The glTF skin's joints: read from the file, so helper nodes that the
    # importer turned into bones do not deform.
    import struct
    with open(src, "rb") as f:
        data = f.read()
    n = struct.unpack_from("<I", data, 12)[0]
    gj = json.loads(data[20:20 + n])
    joint_names = {gj["nodes"][j].get("name", "") for j in gj["skins"][0]["joints"]}
    deform = 0
    for b in arm.data.bones:
        b.use_deform = b.name in joint_names
        deform += b.use_deform

    # Drop the imported weights and armature binding.
    for m in list(mesh.modifiers):
        if m.type == "ARMATURE":
            mesh.modifiers.remove(m)
    mesh.vertex_groups.clear()
    world = mesh.matrix_world.copy()
    mesh.parent = None
    mesh.matrix_world = world

    # Parent with automatic weights; capture what Blender reports.
    bpy.ops.object.select_all(action="DESELECT")
    mesh.select_set(True)
    arm.select_set(True)
    bpy.context.view_layer.objects.active = arm
    log_r, log_w = os.pipe()
    saved = os.dup(1)
    sys.stdout.flush()
    os.dup2(log_w, 1)
    t0 = time.perf_counter()
    try:
        bpy.ops.object.parent_set(type="ARMATURE_AUTO")
    finally:
        sys.stdout.flush()
        os.dup2(saved, 1)
        os.close(log_w)
    wall = time.perf_counter() - t0
    with os.fdopen(log_r) as f:
        printed = f.read()
    print(printed, end="")
    warnings = [l.strip() for l in printed.splitlines() if l.strip()]

    names = {g.index: g.name for g in mesh.vertex_groups}
    mw = mesh.matrix_world
    pos, wts = [], []
    for v in mesh.data.vertices:
        p = mw @ v.co
        # Blender Z up -> glTF Y up.
        pos.append([p.x, p.z, -p.y])
        wts.append([[names[g.group], g.weight] for g in v.groups if g.weight > 0.0])
    res = {
        "blender": bpy.app.version_string,
        "source": os.path.basename(src),
        "deform_bones": deform,
        "parent_set_seconds": wall,
        "warnings": warnings,
        "positions": pos,
        "weights": wts,
    }
    os.makedirs(os.path.dirname(os.path.abspath(out)), exist_ok=True)
    with open(out, "w") as f:
        json.dump(res, f)
    print("wrote %s: %d vertices, %d deform bones, %.2f s, %d warning lines" % (out, len(pos), deform, wall, len(warnings)))


main()
