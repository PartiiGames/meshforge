# The demo machine (scenes.mjs, machineSteps) built in Blender with bpy, for
# the speed comparison in meshforge-5-machine-v2.mp4. Written for this
# comparison from the meshforge commands (same parts, sizes, segment counts
# and ops: primitives, screw-modifier revolve, arrays, Exact booleans,
# bevels, loop cuts, extrude, inset). Coordinates are meshforge's (Y up).
#
#   blender -b --factory-startup --python machine_bpy.py -- [--out machine.glb]
#
# Prints one line: BLENDER_RESULT {"build_ms":..., "steps":[...], "tris":...}
# SPDX-License-Identifier: MIT OR Apache-2.0
import json
import math
import sys
import time

import bmesh
import bpy
from mathutils import Matrix, Vector

argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
OUT = argv[argv.index("--out") + 1] if "--out" in argv else None

# Start from an empty scene (untimed).
for o in list(bpy.data.objects):
    bpy.data.objects.remove(o, do_unlink=True)

MATS = {}


def mat(obj, name, color, rough=0.8, metallic=0.0):
    m = MATS.get(name)
    if m is None:
        m = bpy.data.materials.new(name)
        m.use_nodes = True
        p = m.node_tree.nodes["Principled BSDF"]
        p.inputs["Base Color"].default_value = (*color, 1)
        p.inputs["Roughness"].default_value = rough
        p.inputs["Metallic"].default_value = metallic
        MATS[name] = m
    obj.data.materials.clear()
    obj.data.materials.append(m)


def activate(obj):
    bpy.ops.object.select_all(action="DESELECT")
    obj.select_set(True)
    bpy.context.view_layer.objects.active = obj


def bake(obj):
    activate(obj)
    bpy.ops.object.transform_apply(location=True, rotation=True, scale=True)
    return obj


# Rotations that turn Blender's Z-axis primitives to a meshforge axis.
ROT = {"y": (-math.pi / 2, 0, 0), "z": (0, 0, 0), "x": (0, math.pi / 2, 0)}


def cyl(name, r, h, seg, center=(0, 0, 0), axis="y"):
    bpy.ops.mesh.primitive_cylinder_add(vertices=seg, radius=r, depth=h, location=center, rotation=ROT[axis])
    o = bpy.context.active_object
    o.name = name
    return bake(o)


def cube(name, size, center):
    bpy.ops.mesh.primitive_cube_add(size=1, location=center, scale=size)
    o = bpy.context.active_object
    o.name = name
    return bake(o)


def apply_mod(obj, mod):
    activate(obj)
    bpy.ops.object.modifier_apply(modifier=mod.name)


def boolean(a, b, op):
    m = a.modifiers.new("bool", "BOOLEAN")
    m.operation = op
    m.solver = "EXACT"
    # Faces from `b` keep b's material, as meshforge's boolean does (the
    # default, INDEX, would give them a's material by slot number).
    m.material_mode = "TRANSFER"
    m.object = b
    apply_mod(a, m)
    bpy.data.objects.remove(b, do_unlink=True)


def radial_array(obj, count, axis="y"):
    e = bpy.data.objects.new("pivot", None)
    bpy.context.scene.collection.objects.link(e)
    ang = 2 * math.pi / count
    e.rotation_euler = {"y": (0, ang, 0), "z": (0, 0, ang), "x": (ang, 0, 0)}[axis]
    m = obj.modifiers.new("ring", "ARRAY")
    m.count = count
    m.use_relative_offset = False
    m.use_object_offset = True
    m.offset_object = e
    apply_mod(obj, m)
    bpy.data.objects.remove(e, do_unlink=True)


def join(objs, name):
    bpy.ops.object.select_all(action="DESELECT")
    for o in objs:
        o.select_set(True)
    bpy.context.view_layer.objects.active = objs[0]
    bpy.ops.object.join()
    objs[0].name = name
    return objs[0]


def edit(obj, fn):
    bm = bmesh.new()
    bm.from_mesh(obj.data)
    bm.verts.ensure_lookup_table()
    fn(bm)
    bm.to_mesh(obj.data)
    bm.free()
    obj.data.update()


def is_vertical(e, deg=10):
    d = (e.verts[1].co - e.verts[0].co).normalized()
    return abs(d.y) >= math.cos(math.radians(deg))


def bevel_edges(bm, edges, width, segs):
    bmesh.ops.bevel(bm, geom=edges, offset=width, segments=segs, affect="EDGES", profile=0.5)


def from_pydata(name, verts, faces):
    me = bpy.data.meshes.new(name)
    me.from_pydata(verts, [], faces)
    o = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(o)
    return o


# ------------------------------------------------------------------ steps ---
def base():
    prof = [(0, 0), (0.42, 0), (0.42, 0.08), (0.32, 0.12), (0.26, 0.3), (0, 0.3)]
    # Profile in the XY plane (x = radius, y = height), spun round Y by a Screw modifier.
    o = from_pydata("base", [], [])
    me = o.data
    bm = bmesh.new()
    vs = [bm.verts.new((r, y, 0)) for r, y in prof]
    for a, b in zip(vs, vs[1:]):
        bm.edges.new((a, b))
    bm.to_mesh(me)
    bm.free()
    m = o.modifiers.new("lathe", "SCREW")
    m.axis = "Y"
    m.steps = 48
    m.render_steps = 48
    m.angle = 2 * math.pi
    m.use_merge_vertices = True
    m.use_normal_calculate = True
    apply_mod(o, m)
    mat(o, "steel", (0.18, 0.19, 0.21), 0.45, 0.7)


def bolts():
    b = cyl("bolts", 0.022, 0.04, 6, (0.37, 0.1, 0))
    radial_array(b, 8)
    mat(b, "chrome", (0.8, 0.8, 0.82), 0.25, 1)
    join([bpy.data.objects["base"], b], "base")


def turret():
    t = cyl("turret", 0.22, 0.34, 32, (0, 0.47, 0))
    edit(t, lambda bm: bevel_edges(bm, [e for e in bm.edges if all(abs(v.co.y - 0.64) < 1e-5 for v in e.verts)], 0.03, 2))
    mat(t, "orange", (0.85, 0.32, 0.03), 0.5)
    s = cyl("shoulder", 0.12, 0.36, 24, (0, 0.62, 0), axis="z")
    mat(s, "steel", (0.18, 0.19, 0.21), 0.45, 0.7)
    boolean(t, s, "UNION")


def upper():
    u = cube("upper", (0.16, 0.8, 0.14), (0, 0.96, 0))

    def f(bm):
        bmesh.ops.subdivide_edges(bm, edges=[e for e in bm.edges if is_vertical(e)], cuts=2, use_grid_fill=True)
        mid = [v for v in bm.verts if 0.8 < v.co.y < 1.12]
        c = sum((v.co for v in mid), Vector()) / len(mid)
        for v in mid:
            v.co.x = c.x + (v.co.x - c.x) * 0.8
            v.co.z = c.z + (v.co.z - c.z) * 0.8
        bevel_edges(bm, [e for e in bm.edges if is_vertical(e, 20)], 0.025, 2)

    edit(u, f)
    mat(u, "orange", (0.85, 0.32, 0.03), 0.5)


def elbow():
    e = cyl("elbow", 0.1, 0.22, 24, (0, 1.3, 0), axis="z")
    bpy.ops.mesh.primitive_torus_add(major_radius=0.1, minor_radius=0.025, major_segments=32, minor_segments=10, location=(0, 1.3, 0))
    ring = bake(bpy.context.active_object)
    boolean(e, ring, "UNION")
    mat(e, "steel", (0.18, 0.19, 0.21), 0.45, 0.7)


def forearm():
    v = []
    for x, s in ((0.05, 1.0), (0.56, 0.7)):
        for y, z in ((-0.07, -0.06), (0.07, -0.06), (0.07, 0.06), (-0.07, 0.06)):
            v.append((x, 1.3 + y * s, z * s))
    faces = [(0, 3, 2, 1), (4, 5, 6, 7), (0, 1, 5, 4), (1, 2, 6, 5), (2, 3, 7, 6), (3, 0, 4, 7)]
    f = from_pydata("fore", v, faces)
    mat(f, "orange", (0.85, 0.32, 0.03), 0.5)
    join([f, bpy.data.objects["elbow"]], "fore")


def hand():
    h = cyl("hand", 0.06, 0.08, 20, (0.6, 1.3, 0), axis="x")
    p = cube("palm", (0.04, 0.16, 0.06), (0.66, 1.3, 0))

    def f(bm):
        bmesh.ops.subdivide_edges(bm, edges=[e for e in bm.edges if is_vertical(e)], cuts=2, use_grid_fill=True)
        bm.faces.ensure_lookup_table()
        sel = [fc for fc in bm.faces if fc.normal.x > 0.99 and (fc.calc_center_median().y > 1.33 or fc.calc_center_median().y < 1.27)]
        for fc in sel:
            r = bmesh.ops.extrude_face_region(bm, geom=[fc])
            nv = [g for g in r["geom"] if isinstance(g, bmesh.types.BMVert)]
            bmesh.ops.translate(bm, verts=nv, vec=(0.12, 0, 0))
            bmesh.ops.delete(bm, geom=[fc], context="FACES")

    edit(p, f)
    join([h, p], "hand")
    mat(bpy.data.objects["hand"], "chrome", (0.8, 0.8, 0.82), 0.25, 1)


def gear(name, teeth, r, cx, cy, cz, color):
    g = cyl(name, r, 0.08, teeth * 4)
    t = cube(name + "_t", (0.07, 0.08, math.pi * 2 * r / teeth * 0.5), (r + 0.025, 0, 0))
    radial_array(t, teeth)
    boolean(g, t, "UNION")
    bore = cyl(name + "_h", r * 0.25, 0.3, 24)
    boolean(g, bore, "DIFFERENCE")
    g.rotation_euler = (math.pi / 2, 0, 0)
    g.location = (cx, cy, cz)
    bake(g)
    mat(g, name + "_m", color, 0.35, 0.8)


def frame():
    fr = cube("frame", (1.3, 1.1, 0.06), (1.75, 0.55, -0.5))

    def f(bm):
        bm.faces.ensure_lookup_table()
        front = [fc for fc in bm.faces if fc.normal.z > 0.99]
        rim = list(front[0].edges)
        bmesh.ops.inset_region(bm, faces=front, thickness=0.06, depth=-0.02)
        bevel_edges(bm, rim, 0.012, 2)

    edit(fr, f)
    a = cyl("axles", 0.05, 0.2, 16, (1.5, 0.75, -0.42), axis="z")
    a2 = cyl("axle2", 0.05, 0.2, 16, (2.03, 0.75, -0.42), axis="z")
    join([fr, a, a2], "frame")
    mat(bpy.data.objects["frame"], "steel", (0.18, 0.19, 0.21), 0.45, 0.7)


STEPS = [
    ("base", base), ("bolts", bolts), ("turret", turret), ("upper", upper), ("elbow", elbow),
    ("forearm", forearm), ("hand", hand),
    ("gearA", lambda: gear("gearA", 24, 0.3, 1.5, 0.75, -0.4, (0.75, 0.6, 0.2))),
    ("gearB", lambda: gear("gearB", 15, 0.18, 1.5 + 0.3 + 0.18 + 0.05, 0.75, -0.4, (0.55, 0.57, 0.62))),
    ("frame", frame),
]

steps = []
t0 = time.perf_counter()
for name, fn in STEPS:
    t = time.perf_counter()
    fn()
    steps.append({"step": name, "ms": round((time.perf_counter() - t) * 1e3, 3)})
build_ms = (time.perf_counter() - t0) * 1e3

# Untimed: count triangles and export.
tris = 0
objs = {}
for o in bpy.data.objects:
    if o.type == "MESH":
        o.data.calc_loop_triangles()
        objs[o.name] = len(o.data.loop_triangles)
        tris += objs[o.name]
if OUT:
    # Shading for the export (untimed), the rule meshforge's export_glb uses
    # (normals "auto"): smooth, with hard edges where faces meet at more
    # than 30 degrees. Blender's primitives come flat and the Screw modifier
    # smooth everywhere, so set it on every object the same way.
    for o in bpy.data.objects:
        if o.type != "MESH":
            continue
        bm = bmesh.new()
        bm.from_mesh(o.data)
        for f in bm.faces:
            f.smooth = True
        for e in bm.edges:
            e.smooth = not (len(e.link_faces) == 2 and e.calc_face_angle(0) > math.radians(30))
        bm.to_mesh(o.data)
        bm.free()
    bpy.ops.export_scene.gltf(filepath=OUT, export_format="GLB", export_yup=False, export_apply=True)
print("BLENDER_RESULT " + json.dumps({"build_ms": build_ms, "steps": steps, "tris": tris, "objects": objs, "version": bpy.app.version_string}))
