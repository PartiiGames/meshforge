# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Blender's automatic weights (bone heat) on the meshes and bones that the
# meshforge test `weights_reach_report` writes (MF_REACH_DUMP), for the
# weight-reach comparison. Black-box use of Blender's public Python API.
#
#   blender -b --factory-startup --python bench-blender/heat_dump.py -- IN.json OUT.json
#
# IN.json: [{name, positions, tris, bones: [{name, parent, head, tail}]}],
# the bones being meshforge's deforming bone segments. OUT.json: per case,
# one row per vertex in the input order, its weights by bone name; read back
# with MF_REACH_BLENDER.
import json
import sys

import bpy


def main():
    argv = sys.argv[sys.argv.index("--") + 1:]
    cases = json.load(open(argv[0]))
    out = {}
    for c in cases:
        bpy.ops.wm.read_factory_settings(use_empty=True)
        me = bpy.data.meshes.new("m")
        me.from_pydata([tuple(p) for p in c["positions"]], [], [tuple(t) for t in c["tris"]])
        me.update()
        ob = bpy.data.objects.new("m", me)
        bpy.context.scene.collection.objects.link(ob)
        ad = bpy.data.armatures.new("rig")
        arm = bpy.data.objects.new("rig", ad)
        bpy.context.scene.collection.objects.link(arm)
        bpy.context.view_layer.objects.active = arm
        bpy.ops.object.mode_set(mode="EDIT")
        for b in c["bones"]:
            e = ad.edit_bones.new(b["name"])
            e.head = b["head"]
            e.tail = b["tail"]
        for b in c["bones"]:
            if b["parent"]:
                ad.edit_bones[b["name"]].parent = ad.edit_bones[b["parent"]]
        bpy.ops.object.mode_set(mode="OBJECT")
        bpy.ops.object.select_all(action="DESELECT")
        ob.select_set(True)
        arm.select_set(True)
        bpy.context.view_layer.objects.active = arm
        bpy.ops.object.parent_set(type="ARMATURE_AUTO")
        names = {g.index: g.name for g in ob.vertex_groups}
        out[c["name"]] = [
            {names[g.group]: g.weight for g in v.groups if g.weight > 0.0} for v in me.vertices
        ]
        print("case", c["name"], len(me.vertices), "vertices,", len(ob.vertex_groups), "groups")
    json.dump(out, open(argv[1], "w"))


main()
