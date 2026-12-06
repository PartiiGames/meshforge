# SPDX-License-Identifier: MIT OR Apache-2.0
"""Hand-made Blender (bpy) solutions of the multi-step tasks, for dry runs of the checks;
never shown to an agent. Each step is one script for tool.py call. Coordinates in the task
text are glTF's (Y up); Blender is Z up, so V(x, y, z) = (x, -z, y)."""

PRE = r'''
import bpy, bmesh, math
from mathutils import Matrix, Vector
def V(x, y, z): return (x, -z, y)
def O(n): return bpy.data.objects[n]
def bake(o):
    mw = o.matrix_world.copy(); o.parent = None; o.matrix_world = mw
    o.data.transform(o.matrix_world); o.matrix_world = Matrix.Identity(4)
def mesh_obj(name, verts, faces):
    me = bpy.data.meshes.new(name); me.from_pydata([V(*p) for p in verts], [], faces); me.update()
    bm = bmesh.new(); bm.from_mesh(me); bmesh.ops.recalc_face_normals(bm, faces=bm.faces); bm.to_mesh(me); bm.free()
    o = bpy.data.objects.new(name, me); bpy.context.scene.collection.objects.link(o); return o
def cube(name, c, s):
    p = [(c[0] + x * s[0] / 2, c[1] + y * s[1] / 2, c[2] + z * s[2] / 2) for x in (-1, 1) for y in (-1, 1) for z in (-1, 1)]
    return mesh_obj(name, p, [(0, 1, 3, 2), (4, 6, 7, 5), (0, 4, 5, 1), (2, 3, 7, 6), (0, 2, 6, 4), (1, 5, 7, 3)])
def prism(name, a, b):
    n = len(a); return mesh_obj(name, a + b, [tuple(range(n))[::-1], tuple(range(n, 2 * n))] + [(i, (i + 1) % n, (i + 1) % n + n, i + n) for i in range(n)])
def cyl(name, c, r, h, seg=32, axis='y'):
    ring = [(r * math.cos(2 * math.pi * k / seg), r * math.sin(2 * math.pi * k / seg)) for k in range(seg)]
    if axis == 'y': f = lambda u, v, t: (c[0] + u, c[1] + t, c[2] + v)
    elif axis == 'x': f = lambda u, v, t: (c[0] + t, c[1] + u, c[2] + v)
    else: f = lambda u, v, t: (c[0] + u, c[1] + v, c[2] + t)
    return prism(name, [f(u, v, -h / 2) for u, v in ring], [f(u, v, h / 2) for u, v in ring])
def cut(obj, cutter, op='DIFFERENCE'):
    o = O(obj); m = o.modifiers.new('b', 'BOOLEAN'); m.object = O(cutter); m.operation = op; m.solver = 'EXACT'
    bpy.context.view_layer.objects.active = o; bpy.ops.object.modifier_apply(modifier='b'); bpy.data.objects.remove(O(cutter))
def move(n, d): bake(O(n)); O(n).data.transform(Matrix.Translation(V(*d)))
def scale_about(n, s, piv):
    bake(O(n)); p = Vector(V(*piv)); sx, sy, sz = s
    O(n).data.transform(Matrix.Translation(p) @ Matrix.Diagonal((sx, sz, sy, 1)) @ Matrix.Translation(-p))
def tube(name, path, ro, ri, seg=48):
    import itertools
    P = [Vector(p) for p in path]; n = len(P); verts = []; faces = []
    for i in range(n):
        t = (P[min(i + 1, n - 1)] - P[max(i - 1, 0)]).normalized()
        u = t.cross(Vector((0, 0, 1))).normalized(); v = t.cross(u)
        for r in (ro, ri):
            verts += [tuple(P[i] + r * (math.cos(2 * math.pi * k / seg) * u + math.sin(2 * math.pi * k / seg) * v)) for k in range(seg)]
    R = lambda i, w, k: (2 * i + w) * seg + k % seg
    for i in range(n - 1):
        for k in range(seg):
            faces += [(R(i, 0, k), R(i, 0, k + 1), R(i + 1, 0, k + 1), R(i + 1, 0, k)), (R(i, 1, k), R(i + 1, 1, k), R(i + 1, 1, k + 1), R(i, 1, k + 1))]
    for k in range(seg):
        faces += [(R(0, 0, k), R(0, 1, k), R(0, 1, k + 1), R(0, 0, k + 1)), (R(n - 1, 0, k), R(n - 1, 0, k + 1), R(n - 1, 1, k + 1), R(n - 1, 1, k))]
    return mesh_obj(name, verts, faces)
'''

S = lambda body: PRE + body

SOLUTIONS = {
    "ms_mug": [S('''
bpy.data.objects.remove(O("body"))
cyl("body", (0, 0.065, 0), 0.04, 0.13, 48); cyl("inner", (0, 0.073, 0), 0.035, 0.134, 48); cut("body", "inner")
move("handle", (0, 0.015, 0))
'''), S('''
bpy.data.objects.remove(O("handle"))
bpy.ops.mesh.primitive_torus_add(major_radius=0.022, minor_radius=0.006, major_segments=48, minor_segments=12, location=V(0.052, 0.065, 0), rotation=(math.pi / 2, 0, 0))
o = bpy.context.active_object; o.name = "handle"; bake(o)
o.data.transform(Matrix.Translation(V(0.052, 0.065, 0)) @ Matrix.Diagonal((1.0, 1, 1.45, 1)) @ Matrix.Translation(-Vector(V(0.052, 0.065, 0))))
'''), S('''
bake(O("handle")); O("handle").data.transform(Matrix.Rotation(math.pi, 4, 'Z'))
''')],
    "ms_cabinet": [S('''cube("cut", (0, 0.675, 0.05), (0.5, 0.15, 0.4)); cut("cabinet", "cut")'''),
                   S('''cube("drawer", (0, 0.675, 0.025), (0.49, 0.14, 0.35)); cube("knob", (0, 0.675, 0.215), (0.03, 0.03, 0.03))'''),
                   S('''move("drawer", (0, 0, 0.25)); move("knob", (0, 0, 0.25))''')],
    "ms_sword": [S('''scale_about("blade", (1, 4 / 3, 1), (0, 0.2, 0))'''),
                 S('''cube("guard", (0, 0.19, 0), (0.22, 0.03, 0.03))'''),
                 S('''
bpy.data.objects.remove(O("blade"))
pr = [(-0.025, 0.2), (0.025, 0.2), (0.025, 0.9), (0, 1.0), (-0.025, 0.9)]
prism("blade", [(x, y, -0.004) for x, y in pr], [(x, y, 0.004) for x, y in pr])
''')],
    "ms_box_lid": [S('''cube("cut", (0, 37, 0), (92, 66, 62)); cut("box", "cut")'''),
                   S('''cube("lid", (0, 62.5, 0), (100, 5, 70))'''),
                   S('''cyl("hole", (0, 62.5, 0), 10, 20); cut("lid", "hole")''')],
    "ms_house": [S('''
for i, (x, z) in enumerate([(1.5, 2.4), (-1.5, 2.4), (1.5, -2.4), (-1.5, -2.4)]):
    cube("w", (x, 1.5, z), (1, 1, 0.4)); cut("walls", "w")
'''), S('''cube("door", (0, 1.2, 2.4), (1, 2, 0.4)); cut("walls", "door"); cube("chimney", (1.5, 4.75, -1.0), (0.6, 1.5, 0.6))'''),
                 S('''
for n in ("walls", "roof", "chimney"):
    scale_about(n, (1.5, 1.5, 1.5), (0, 0, 0))
''')],
    "ms_table": [S('''
move("top", (0, -0.1, 0))
for k in range(1, 5): scale_about(f"leg_{k}", (1, 6 / 7, 1), (0, 0, 0))
'''), S('''
bpy.data.objects.remove(O("top"))
pts = []
for cx, cz, a0 in ((0.75, 0.40, 0), (-0.75, 0.40, 90), (-0.75, -0.40, 180), (0.75, -0.40, 270)):
    for i in range(9):
        a = math.radians(a0 + 90 * i / 8); pts.append((cx + 0.05 * math.cos(a), cz + 0.05 * math.sin(a)))
prism("top", [(x, 0.60, z) for x, z in pts], [(x, 0.65, z) for x, z in pts])
'''), S('''cube("shelf", (0, 0.135, 0), (1.3, 0.03, 0.7))''')],
    "ms_pipe": [S('''
bpy.data.objects.remove(O("pipe"))
arc = [(140 + 60 * math.sin(math.radians(a)), 80 - 60 * math.cos(math.radians(a)), 0) for a in range(6, 90, 6)]
tube("pipe", [(0, 20, 0), (140, 20, 0)] + arc + [(200, 80, 0), (200, 300, 0)], 20, 15)
'''), S('''cyl("flange", (200, 295, 0), 45, 10, 64); cyl("bore", (200, 295, 0), 15, 12, 48); cut("flange", "bore")''')],
    "ms_robot_arm": [S('''cube("claw", (0, 1.075, 0), (0.2, 0.15, 0.1))'''), S('''
arm = [o for o in bpy.data.objects if o.type == 'ARMATURE'][0]
for o in [o for o in bpy.data.objects if o.type == 'MESH']:
    for m in [m for m in o.modifiers if m.type == 'ARMATURE']: o.modifiers.remove(m)
    o.vertex_groups.clear(); bake(o)
bpy.ops.object.select_all(action='DESELECT')
for o in bpy.data.objects:
    if o.type == 'MESH': o.select_set(True)
arm.select_set(True); bpy.context.view_layer.objects.active = arm
bpy.ops.object.parent_set(type='ARMATURE_AUTO')
''')],
    "ms_chair": [S('''
cube("arm_left", (-0.2, 0.65, 0), (0.05, 0.04, 0.4)); cube("arm_right", (0.2, 0.65, 0), (0.05, 0.04, 0.4))
cube("post_left", (-0.2, 0.56, 0), (0.03, 0.18, 0.03)); cube("post_right", (0.2, 0.56, 0), (0.03, 0.18, 0.03))
'''), S('''scale_about("backrest", (1, 0.63 / 0.43, 1), (0, 0.47, 0))''')],
    "ms_fence": [S('''
def dup(src, name, d):
    o = O(src).copy(); o.data = O(src).data.copy(); o.name = name; bpy.context.scene.collection.objects.link(o); move(name, d)
dup("post_1", "post_3", (4, 0, 0))
for r in ("rail_1", "rail_2"): scale_about(r, (4.1 / 2.1, 1, 1), (-0.05, 0, 0))
for k in range(1, 10): dup(f"picket_{k}", f"picket_{k + 9}", (2, 0, 0))
'''), S('''
for k in range(2, 19, 2): bpy.data.objects.remove(O(f"picket_{k}"))
''')],
    "ms_bracket": [S('''
for x in (25, -25):
    cyl("h", (x, 4, -10), 4, 20); cut("bracket", "h")
'''), S('''
st = [(16 + 4 * math.cos(math.radians(a)), 40 + 4 * math.sin(math.radians(a))) for a in range(-90, 91, 10)] + \\
     [(-16 + 4 * math.cos(math.radians(a)), 40 + 4 * math.sin(math.radians(a))) for a in range(90, 271, 10)]
prism("slot", [(x, y, 18) for x, y in st], [(x, y, 34) for x, y in st]); cut("bracket", "slot")
'''), S('''
cube("corner", (0, 58.5, 28.5), (84, 5, 5)); cyl("round", (0, 56, 26), 4, 86, 64, axis='x'); cut("corner", "round"); cut("bracket", "corner")
''')],
}

TAV = r'''
def join(name, objs):
    for o in objs: o.select_set(False)
    bpy.ops.object.select_all(action='DESELECT')
    for o in objs: o.select_set(True)
    bpy.context.view_layer.objects.active = objs[0]
    bpy.ops.object.join(); objs[0].name = name; objs[0].data.name = name
def table(name, x, z, h=0.75):
    p = [cube(name + 't', (x, h - 0.02, z), (1.6, 0.04, 0.9))]
    for dx in (-0.72, 0.72):
        for dz in (-0.37, 0.37): p.append(cube(name + 'l', (x + dx, (h - 0.03) / 2, z + dz), (0.06, h - 0.03, 0.06)))
    join(name, p)
def chair(name, x, z, back_z=-1, sx=0.45, sz=0.5):
    hx, hz = sx / 2, sz / 2
    p = [cube(name + 's', (x, 0.43, z), (sx, 0.04, sz))]
    for dx in (-hx + 0.02, hx - 0.02):
        for dz in (-hz + 0.02, hz - 0.02):
            top = 0.9 if (dz * back_z > 0 and sz >= sx) or (dx * back_z > 0 and sx > sz) else 0.41
            p.append(cube(name + 'l', (x + dx, top / 2, z + dz), (0.04, top, 0.04)))
    if sz >= sx: p.append(cube(name + 'b', (x, 0.7, z + back_z * (hz - 0.02)), (sx - 0.08, 0.3, 0.02)))
    else: p.append(cube(name + 'b', (x + back_z * (hx - 0.02), 0.7, z), (0.02, 0.3, sz - 0.08)))
    join(name, p)
def barrel(name, x, z, h=0.9):
    prof = [(0.26 + 0.04 * math.sin(math.pi * i / 8), h * i / 8) for i in range(9)]
    seg = 32; verts = [(x + r * math.cos(2 * math.pi * k / seg), y, z + r * math.sin(2 * math.pi * k / seg)) for r, y in prof for k in range(seg)]
    faces = [(i * seg + k, i * seg + (k + 1) % seg, (i + 1) * seg + (k + 1) % seg, (i + 1) * seg + k) for i in range(8) for k in range(seg)]
    faces += [tuple(range(seg)), tuple(8 * seg + k for k in range(seg))]
    p = [mesh_obj(name + 'b', verts, faces)]
    for f in (0.15, 0.85):
        p.append(cyl(name + 'h', (x, f * h, z), 0.3, 0.04))
    join(name, p)
def crate(name, x, z, y0=0.0): cube(name, (x, y0 + 0.3, z), (0.6, 0.6, 0.6))
'''


def ST(body):
    return PRE + TAV + body


SOLUTIONS["ms_tavern"] = [
    ST("table('table_1', -3, 0); table('table_2', 0, 0); table('table_3', 3, 0)"),
    ST("chair('chair_1', -3, -0.8, -1); chair('chair_2', -3, 0.8, 1); chair('chair_3', 0, -0.8, -1); chair('chair_4', 0, 0.8, 1); chair('chair_5', 3, -0.8, -1); chair('chair_6', 3, 0.8, 1)"),
    ST("barrel('barrel_1', 4.2, 3.2); barrel('barrel_2', 3.4, 3.2); barrel('barrel_3', 4.2, 2.4); barrel('barrel_4', 3.4, 2.4)"),
    ST("crate('crate_1', -4.2, -3.2); crate('crate_2', -3.4, -3.2); crate('crate_3', -4.2, -3.2, 0.6)"),
    ST("move('table_2', (1, 0, 0)); move('chair_3', (1, 0, 0)); move('chair_4', (1, 0, 0))"),
    ST("bpy.data.objects.remove(O('table_3'))\np = [cyl('t3t', (3, 0.73, 0), 0.6, 0.04), cyl('t3l', (3, 0.355, 0), 0.05, 0.71)]\njoin('table_3', p)"),
    ST("bpy.data.objects.remove(O('chair_1')); bpy.data.objects.remove(O('chair_2'))\nchair('chair_1', -3, -0.8, -1, 0.5, 0.45); chair('chair_2', -3, 0.8, 1, 0.5, 0.45)"),
    ST("\n".join(f"bpy.data.objects.remove(O('barrel_{k}'))" for k in range(1, 5)) + "\nbarrel('barrel_1', 4.2, 3.2, 1.1); barrel('barrel_2', 3.4, 3.2, 1.1); barrel('barrel_3', 4.2, 2.4, 1.1); barrel('barrel_4', 3.4, 2.4, 1.1)"),
    ST("bpy.data.objects.remove(O('chair_6')); bpy.data.objects.remove(O('crate_2'))"),
    ST("table('table_4', -3, 2.6); chair('chair_7', -3, 1.8, -1); chair('chair_8', -3, 3.4, 1)"),
    ST("bpy.data.objects.remove(O('table_1')); table('table_1', -3, 0, 0.85)"),
    ST("p = [cube('hw', (0, 1.5, -9), (5.4, 3.0, 4.4)), prism('hr', [(-3, 3.0, -11.5), (-3, 3.0, -6.5), (-3, 4.8, -9)], [(3, 3.0, -11.5), (3, 3.0, -6.5), (3, 4.8, -9)]),"
       " cube('hd', (0, 1.0, -6.78), (0.9, 2.0, 0.1)), cube('hw1', (-1.8, 1.5, -6.78), (0.8, 0.9, 0.1)), cube('hw2', (1.8, 1.5, -6.78), (0.8, 0.9, 0.1)),"
       " cube('hc', (1.5, 4.5, -10), (0.5, 2.0, 0.5))]\njoin('house', p)"),
]
