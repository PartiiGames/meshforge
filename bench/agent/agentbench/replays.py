# SPDX-License-Identifier: MIT OR Apache-2.0
"""Scripted tool calls for the mock model: 2 tasks solved on each surface, plus one
deliberate failure (a plate with 2 of its 4 holes) so the fail path is exercised.
Tasks without a script get a final answer with no tool call (an empty scene: fail).
"""
import json
import math

R_HEX = 17.0 / math.sqrt(3.0)  # circumradius of a hexagon 17 across flats


def _mf(cmds):
    return {"commands": json.dumps(cmds)}


def _leg_cmds(name, x, z):
    return [{"op": "create_primitive", "kind": "cube", "name": name, "size": 1, "center": [x, 0.355, z]},
            {"op": "transform", "object": name, "target": "object", "scale": [0.07, 0.71, 0.07], "pivot": "bbox_center"}]


MESHFORGE = {
    "part_hex_nut": [
        _mf([{"op": "create_primitive", "kind": "cylinder", "name": "nut", "radius": R_HEX, "height": 8, "segments": 6, "center": [0, 4, 0]},
             {"op": "create_primitive", "kind": "cylinder", "name": "drill", "radius": 5, "height": 20, "segments": 32, "center": [0, 4, 0]},
             {"op": "boolean", "object": "nut", "with": "drill", "mode": "difference"},
             {"op": "delete_object", "object": "drill"}]),
        _mf({"op": "query", "object": "nut", "include": ["counts", "bbox", "validate"]}),
    ],
    "prop_table": [
        _mf([{"op": "create_primitive", "kind": "cube", "name": "top", "size": 1, "center": [0, 0.735, 0]},
             {"op": "transform", "object": "top", "target": "object", "scale": [1.6, 0.05, 0.9], "pivot": "bbox_center"}]
            + _leg_cmds("leg1", 0.72, 0.37) + _leg_cmds("leg2", -0.72, 0.37)
            + _leg_cmds("leg3", 0.72, -0.37) + _leg_cmds("leg4", -0.72, -0.37)),
        _mf({"op": "query"}),
    ],
    "part_plate_4holes": [
        _mf([{"op": "create_primitive", "kind": "cube", "name": "plate", "size": 1, "center": [0, 5, 0]},
             {"op": "transform", "object": "plate", "target": "object", "scale": [120, 10, 80], "pivot": "bbox_center"},
             {"op": "create_primitive", "kind": "cylinder", "name": "d1", "radius": 5, "height": 30, "segments": 32, "center": [45, 5, 25]},
             {"op": "boolean", "object": "plate", "with": "d1", "mode": "difference"},
             {"op": "delete_object", "object": "d1"},
             {"op": "create_primitive", "kind": "cylinder", "name": "d2", "radius": 5, "height": 30, "segments": 32, "center": [-45, 5, 25]},
             {"op": "boolean", "object": "plate", "with": "d2", "mode": "difference"},
             {"op": "delete_object", "object": "d2"}]),
    ],
}

_BL_HELPERS = '''
def apply_modifiers(obj):
    dg = bpy.context.evaluated_depsgraph_get()
    me = bpy.data.meshes.new_from_object(obj.evaluated_get(dg))
    obj.modifiers.clear()
    old = obj.data
    obj.data = me
    if old.users == 0:
        bpy.data.meshes.remove(old)

def drill(obj, x, y, r, depth, z):
    bpy.ops.mesh.primitive_cylinder_add(vertices=32, radius=r, depth=depth, location=(x, y, z))
    d = bpy.context.active_object
    m = obj.modifiers.new("hole", 'BOOLEAN')
    m.operation = 'DIFFERENCE'; m.object = d; m.solver = 'EXACT'
    apply_modifiers(obj)
    bpy.data.objects.remove(d, do_unlink=True)
'''

_BL_REPORT = '''
dg = bpy.context.evaluated_depsgraph_get()
for obj in bpy.context.scene.objects:
    if obj.type != 'MESH':
        continue
    bm = bmesh.new(); bm.from_object(obj, dg); bm.transform(obj.matrix_world)
    zs = [v.co.z for v in bm.verts]
    print(obj.name, "tris", sum(len(f.verts) - 2 for f in bm.faces),
          "boundary", sum(1 for e in bm.edges if e.is_boundary), "volume", round(bm.calc_volume(signed=True), 4),
          "euler", len(bm.verts) - len(bm.edges) + len(bm.faces), "z", round(min(zs), 4), round(max(zs), 4))
    bm.free()
'''

BLENDER = {
    "part_hex_nut": [
        {"script": _BL_HELPERS + f'''
bpy.ops.mesh.primitive_cylinder_add(vertices=6, radius={R_HEX!r}, depth=8, location=(0, 0, 4), rotation=(0, 0, math.radians(30)))
nut = bpy.context.active_object
nut.name = "nut"
nut.data.transform(nut.matrix_basis); nut.matrix_basis.identity()
drill(nut, 0, 0, 5, 20, 4)
print("nut built")
'''},
        {"script": _BL_REPORT},
    ],
    "prop_table": [
        {"script": '''
def block(name, loc, size):
    bpy.ops.mesh.primitive_cube_add(size=1, location=loc, scale=size)
    o = bpy.context.active_object
    o.name = name
    return o
block("top", (0, 0, 0.735), (1.6, 0.9, 0.05))
for i, (x, y) in enumerate([(0.72, 0.37), (-0.72, 0.37), (0.72, -0.37), (-0.72, -0.37)]):
    block(f"leg{i + 1}", (x, y, 0.355), (0.07, 0.07, 0.71))
print([o.name for o in bpy.context.scene.objects])
'''},
        {"script": _BL_REPORT},
    ],
    "part_plate_4holes": [
        {"script": _BL_HELPERS + '''
bpy.ops.mesh.primitive_cube_add(size=1, location=(0, 0, 5), scale=(120, 80, 10))
plate = bpy.context.active_object
plate.data.transform(plate.matrix_basis); plate.matrix_basis.identity()
drill(plate, 45, 25, 5, 30, 5)
drill(plate, -45, 25, 5, 30, 5)
'''},
    ],
}

REPLAYS = {"meshforge": MESHFORGE, "blender": BLENDER}
