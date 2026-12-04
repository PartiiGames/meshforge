# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Armpit comparison on the demo mannequin (testdata/synth/rig_mannequin.json,
# dressed: shirt, trousers, shoes; plain head and hands). Black-box use of
# Blender's public Python API only; no Blender code is read or copied.
#
#   blender -b --factory-startup --python bench-blender/armpit_weights.py -- \
#     DUMP.json OUT_DIR [weights-key ...]
#
# DUMP.json is written by the meshforge test `mannequin_armpit_report`
# (MF_ARMPIT_DUMP): every part's vertices, triangles, colour and meshforge's
# weights under one or more keys. This script
#   1. builds the parts and an armature from the same joints,
#   2. parents every part with automatic weights (Blender's bone heat) and
#      writes the shirt's weights, one row per vertex in meshforge's order,
#      to OUT_DIR/blender_weights.json (read back by the test with
#      MF_ARMPIT_BLENDER),
#   3. renders, for Blender's weights and each meshforge key, the shirt
#      coloured by the upper-arm weight (blue 0 .. red 1) at rest and with
#      both arms raised 150 degrees at the upper-arm joints, the other parts
#      in their own colours (the figure stays dressed). Cycles on the CPU, headless.
import json
import math
import os
import sys

import bpy
from mathutils import Matrix, Vector


def to_b(p):
    # meshforge is Y up, front +Z; Blender is Z up, front -Y.
    return Vector((p[0], -p[2], p[1]))


def primary_child(j, kids, pos, parent):
    if not kids:
        return None
    for pref in ("spine", "neck"):
        for c in kids:
            if pref in c.lower():
                return c
    if len(kids) == 1:
        return kids[0]
    d = (pos[j] - pos[parent[j]]).normalized() if parent.get(j) else None
    if d is None:
        return min(kids, key=lambda c: (pos[c] - pos[j]).length)
    return max(kids, key=lambda c: (pos[c] - pos[j]).normalized().dot(d))


def build_armature(joints):
    pos = {j["name"]: to_b(j["head"]) for j in joints}
    parent = {j["name"]: j.get("parent") for j in joints}
    kids = {j["name"]: [] for j in joints}
    for j in joints:
        if j.get("parent"):
            kids[j["parent"]].append(j["name"])
    arm_data = bpy.data.armatures.new("rig")
    arm = bpy.data.objects.new("rig", arm_data)
    bpy.context.scene.collection.objects.link(arm)
    bpy.context.view_layer.objects.active = arm
    bpy.ops.object.mode_set(mode="EDIT")
    for j in joints:
        n = j["name"]
        b = arm_data.edit_bones.new(n)
        b.head = pos[n]
        c = primary_child(n, kids[n], pos, parent)
        if c is not None:
            b.tail = pos[c]
        elif j.get("tail"):
            b.tail = to_b(j["tail"])
        else:
            p = parent[n]
            b.tail = pos[n] + 0.5 * (pos[n] - pos[p])
    for j in joints:
        if j.get("parent"):
            b = arm_data.edit_bones[j["name"]]
            b.parent = arm_data.edit_bones[j["parent"]]
            b.use_connect = False
    bpy.ops.object.mode_set(mode="OBJECT")
    return arm


def build_part(o):
    me = bpy.data.meshes.new(o["name"])
    me.from_pydata([tuple(to_b(p)) for p in o["positions"]], [], o["faces"])
    me.update()
    ob = bpy.data.objects.new(o["name"], me)
    bpy.context.scene.collection.objects.link(ob)
    for poly in me.polygons:
        poly.use_smooth = True
    return ob


def heat(w):
    # blue -> cyan -> green -> yellow -> red
    stops = [(0.0, (0.05, 0.1, 0.6)), (0.25, (0.0, 0.6, 0.9)), (0.5, (0.1, 0.8, 0.2)),
             (0.75, (0.95, 0.85, 0.1)), (1.0, (0.9, 0.1, 0.05))]
    w = max(0.0, min(1.0, w))
    for (a, ca), (b, cb) in zip(stops, stops[1:]):
        if w <= b:
            t = (w - a) / (b - a)
            return tuple(ca[k] + t * (cb[k] - ca[k]) for k in range(3))
    return stops[-1][1]


def set_colors(ob, rgb_of_vertex):
    me = ob.data
    if "col" in me.color_attributes:
        me.color_attributes.remove(me.color_attributes["col"])
    attr = me.color_attributes.new("col", "FLOAT_COLOR", "POINT")
    for i in range(len(me.vertices)):
        r, g, b = rgb_of_vertex(i)
        attr.data[i].color = (r, g, b, 1.0)
    me.color_attributes.active_color = attr


def set_groups(ob, rows):
    ob.vertex_groups.clear()
    groups = {}
    for i, row in enumerate(rows):
        for j, w in row.items():
            if j not in groups:
                groups[j] = ob.vertex_groups.new(name=j)
            groups[j].add([i], w, "REPLACE")


def shirt_rows(ob):
    names = {g.index: g.name for g in ob.vertex_groups}
    out = []
    for v in ob.data.vertices:
        out.append({names[g.group]: g.weight for g in v.groups if g.weight > 0.0})
    return out


def pose(arm, deg):
    for side, sgn in (("L_", 1.0), ("R_", -1.0)):
        pb = arm.pose.bones[side + "upperarm"]
        pb.rotation_mode = "QUATERNION"
        pb.matrix_basis = Matrix.Identity(4)
    bpy.context.view_layer.update()
    if not deg:
        return
    for side, sgn in (("L_", 1.0), ("R_", -1.0)):
        pb = arm.pose.bones[side + "upperarm"]
        c = arm.data.bones[side + "upperarm"].head_local
        # meshforge +Z (front) is Blender -Y.
        r = Matrix.Rotation(math.radians(sgn * deg), 4, Vector((0.0, -1.0, 0.0)))
        pb.matrix = Matrix.Translation(c) @ r @ Matrix.Translation(-c) @ pb.matrix
        bpy.context.view_layer.update()


def render(path, center, scale, size):
    sc = bpy.context.scene
    cam = sc.camera
    cam.location = Vector((center[0], -6.0, center[1]))
    cam.data.ortho_scale = scale
    sc.render.resolution_x = size
    sc.render.resolution_y = size
    sc.render.filepath = path
    bpy.ops.render.render(write_still=True)
    print("rendered", path)


def main():
    argv = sys.argv[sys.argv.index("--") + 1:]
    dump, out = argv[0], argv[1]
    keys = argv[2:] or ["per_part"]
    os.makedirs(out, exist_ok=True)
    bpy.ops.wm.read_factory_settings(use_empty=True)
    d = json.load(open(dump))
    arm = build_armature(d["joints"])
    parts = {o["name"]: (build_part(o), o) for o in d["objects"]}

    # Blender's automatic weights on every part at once.
    bpy.ops.object.select_all(action="DESELECT")
    for ob, _ in parts.values():
        ob.select_set(True)
    arm.select_set(True)
    bpy.context.view_layer.objects.active = arm
    bpy.ops.object.parent_set(type="ARMATURE_AUTO")
    blender_rows = {n: shirt_rows(ob) for n, (ob, _) in parts.items()}
    json.dump({"shirt": blender_rows["shirt"], "version": bpy.app.version_string},
              open(os.path.join(out, "blender_weights.json"), "w"))

    sc = bpy.context.scene
    sc.render.engine = "CYCLES"
    sc.cycles.device = "CPU"
    sc.cycles.samples = 24
    sc.cycles.use_denoising = False
    sc.view_settings.view_transform = "Standard"
    world = bpy.data.worlds.new("w")
    world.use_nodes = True
    world.node_tree.nodes["Background"].inputs["Color"].default_value = (0.8, 0.82, 0.85, 1)
    world.node_tree.nodes["Background"].inputs["Strength"].default_value = 0.7
    sc.world = world
    sun = bpy.data.objects.new("sun", bpy.data.lights.new("sun", "SUN"))
    sun.data.energy = 3.0
    sun.rotation_euler = (math.radians(50), math.radians(10), math.radians(-20))
    sc.collection.objects.link(sun)
    mat = bpy.data.materials.new("col")
    mat.use_nodes = True
    nt = mat.node_tree
    attr = nt.nodes.new("ShaderNodeAttribute")
    attr.attribute_name = "col"
    nt.links.new(attr.outputs["Color"], nt.nodes["Principled BSDF"].inputs["Base Color"])
    nt.nodes["Principled BSDF"].inputs["Roughness"].default_value = 0.7
    for ob, _ in parts.values():
        ob.data.materials.append(mat)
    cam = bpy.data.objects.new("cam", bpy.data.cameras.new("cam"))
    cam.data.type = "ORTHO"
    cam.rotation_euler = (math.radians(90), 0, 0)
    sc.collection.objects.link(cam)
    sc.camera = cam
    arm.hide_render = True

    weightings = {"blender": blender_rows}
    for k in keys:
        weightings[k] = {n: o["weights"][k] for n, (_, o) in parts.items() if o["weights"].get(k)}
    for name, rows in weightings.items():
        for n, (ob, o) in parts.items():
            r = rows.get(n) or blender_rows[n]
            set_groups(ob, r)
            if n == "shirt":
                set_colors(ob, lambda i: heat(r[i].get("L_upperarm", 0) + r[i].get("R_upperarm", 0)))
            else:
                col = o.get("color") or [0.5, 0.5, 0.5]
                set_colors(ob, lambda i: tuple(col[:3]))
        for deg in (0, 150):
            pose(arm, deg)
            tag = "%s_%s" % (name, "rest" if deg == 0 else "up150")
            render(os.path.join(out, tag + "_full.png"), (0.0, 1.05 if deg == 0 else 1.2), 2.2, 640)
            render(os.path.join(out, tag + "_armpit.png"), (0.26, 1.2), 0.55, 480)
        pose(arm, 0)


main()
