#!/usr/bin/env python3
"""Makes the session files here with the real meshforge 0.6.0.

    python3 make.py path/to/meshforge-0.6.0

Each case is a list of batches, applied one after the other to one session.
CASE.mfs is what 0.6.0 saved; expected.json holds what 0.6.0 says is in it
(`info`, `query`) and what its GLB export holds, long lists as hashes. tests/sessions_060.rs opens each file
with the current program and compares. Only our own generated shapes.
"""
import base64
import hashlib
import json
import os
import struct
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
OBJ = {"target": "object"}
# SHA-256 of `meshforge` in meshforge-VERSION-x86_64-unknown-linux-gnu.tar.gz
# of the GitHub release (whose own sum is in its SHA256SUMS).
RELEASED = {
    "0.6.0": "f374cfb662774b5ebf9a468f1e7b9e15a2bd9a2f226f2e8456ec15c76330f173",
    "0.7.0": "b7dc65a1edfc10031095b75bcfddbe8f156809f0ead0a84490652b0ff6cd190c",
    "0.7.1": "2fe93078f77637bbe6e7170ac3bb4943e1908690b12d7daba024324577d24982",
}


def op(_op, **k):
    return dict(op=_op, **k)


def cube(name, **k):
    return op("create_primitive", kind="cube", name=name, **k)


def grid(name, n=3, **k):
    return op("create_primitive", kind="grid", name=name, nx=n, ny=n, **k)


def ball(name, **k):
    return op("create_primitive", kind="uv_sphere", name=name, segments=12, rings=6, **k)


def key(action, obj, time, **t):
    return op("keyframe", action=action, object=obj, time=time, transform=t)


def turn(obj, action="turn"):
    return [key(action, obj, 0, euler=[0, 0, 0]), key(action, obj, 1, euler=[0, 0, 90])]


def slide(obj, action="slide"):
    return [key(action, obj, 0, translation=[0, 0, 0]), key(action, obj, 1, translation=[0, 2, 1])]


def move(obj, **k):
    return op("transform", object=obj, target="object", **k)


# ---- glTF files of our own ------------------------------------------------

BOX = (
    [(x, y, z) for x in (-0.5, 0.5) for y in (-0.5, 0.5) for z in (-0.5, 0.5)],
    [0, 1, 3, 0, 3, 2, 4, 6, 7, 4, 7, 5, 0, 4, 5, 0, 5, 1, 2, 3, 7, 2, 7, 6, 0, 2, 6, 0, 6, 4, 1, 5, 7, 1, 7, 3],
)
TET = ([(0, 0, 0), (1, 0, 0), (0, 1, 0), (0, 0, 1)], [0, 2, 1, 0, 1, 3, 0, 3, 2, 1, 2, 3])


class Gltf:
    def __init__(self):
        self.bin = b""
        self.d = {"asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": []}], "nodes": [],
                  "meshes": [], "accessors": [], "bufferViews": []}

    def acc(self, rows, ty, fmt, comp):
        flat = [x for r in rows for x in (r if isinstance(r, (tuple, list)) else [r])]
        raw = struct.pack("<%d%s" % (len(flat), fmt), *flat)
        while len(self.bin) % 4:
            self.bin += b"\0"
        self.d["bufferViews"].append({"buffer": 0, "byteOffset": len(self.bin), "byteLength": len(raw)})
        self.bin += raw
        a = {"bufferView": len(self.d["bufferViews"]) - 1, "componentType": comp, "count": len(rows), "type": ty}
        if ty in ("VEC3", "SCALAR"):
            r = [x if isinstance(x, (tuple, list)) else (x,) for x in rows]
            a["min"], a["max"] = [min(c) for c in zip(*r)], [max(c) for c in zip(*r)]
        self.d["accessors"].append(a)
        return len(self.d["accessors"]) - 1

    def mesh(self, name, shape, **attrs):
        at = {"POSITION": self.acc(shape[0], "VEC3", "f", 5126), **attrs}
        self.d["meshes"].append({"name": name, "primitives": [{"attributes": at, "indices": self.acc(shape[1], "SCALAR", "H", 5123)}]})
        return len(self.d["meshes"]) - 1

    def node(self, root=True, **n):
        self.d["nodes"].append(n)
        k = len(self.d["nodes"]) - 1
        if root:
            self.d["scenes"][0]["nodes"].append(k)
        return k

    def animate(self, name, node, path, times, values):
        an = self.d.setdefault("animations", [])
        a = next((a for a in an if a["name"] == name), None)
        if a is None:
            a = {"name": name, "channels": [], "samplers": []}
            an.append(a)
        ty = "VEC4" if path == "rotation" else "VEC3"
        a["samplers"].append({"input": self.acc(times, "SCALAR", "f", 5126), "output": self.acc(values, ty, "f", 5126), "interpolation": "LINEAR"})
        a["channels"].append({"sampler": len(a["samplers"]) - 1, "target": {"node": node, "path": path}})

    def b64(self):
        self.d["buffers"] = [{"byteLength": len(self.bin), "uri": "data:application/octet-stream;base64," + base64.b64encode(self.bin).decode()}]
        return base64.b64encode(json.dumps(self.d, separators=(",", ":")).encode()).decode()


R90 = [0, 0, 0.7071068, 0.7071068]


def scene_file():
    """Parents, an empty, a shared mesh, a camera, a light, one instanced mesh."""
    g = Gltf()
    g.d["cameras"] = [{"type": "perspective", "perspective": {"yfov": 0.8, "znear": 0.1}}]
    g.d["extensionsUsed"] = ["KHR_lights_punctual", "EXT_mesh_gpu_instancing"]
    g.d["extensions"] = {"KHR_lights_punctual": {"lights": [{"type": "point", "name": "bulb"}]}}
    box, tet = g.mesh("box", BOX), g.mesh("tet", TET)
    lid = g.node(False, name="lid", mesh=tet, translation=[0, 0.5, 0], rotation=R90)
    body = g.node(False, name="body", mesh=box, scale=[1, 2, 1], children=[lid])
    g.node(name="prop", translation=[3, 0, 0], children=[body])
    g.node(name="left", mesh=box, translation=[-3, 0, 0])
    g.node(name="right", mesh=box, translation=[-5, 0, 0], rotation=R90)
    g.node(name="eye", camera=0, translation=[0, 0, 5])
    g.node(name="lamp", extensions={"KHR_lights_punctual": {"light": 0}})
    at = g.acc([(0, 0, 0), (0, 3, 0), (0, 6, 0)], "VEC3", "f", 5126)
    g.node(name="row", mesh=tet, extensions={"EXT_mesh_gpu_instancing": {"attributes": {"TRANSLATION": at}}})
    return g.b64()


def moving_file():
    """Animated nodes: at the origin, away from it, under a parent, an empty."""
    g = Gltf()
    box, tet = g.mesh("box", BOX), g.mesh("tet", TET)
    free = g.node(name="free", mesh=box)
    away = g.node(name="away", mesh=box, translation=[4, 0, 0])
    kid = g.node(False, name="kid", mesh=tet, translation=[0, 1, 0])
    g.node(name="still", translation=[0, 0, 3], children=[kid])
    rider = g.node(False, name="rider", mesh=tet)
    cart = g.node(name="cart", children=[rider])
    for n in (free, away, kid, cart):
        g.animate("go", n, "translation", [0, 1], [(0, 0, 0), (0, 1, 2)])
        g.animate("go", n, "rotation", [0, 1], [(0, 0, 0, 1), tuple(R90)])
    return g.b64()


def skinned_file():
    """Two meshes on one skeleton, with a clip."""
    g = Gltf()
    j = g.acc([(0, 1, 0, 0)] * 8, "VEC4", "B", 5121)
    w = g.acc([(0.5, 0.5, 0, 0)] * 8, "VEC4", "f", 5126)
    a, b = (g.mesh(n, BOX, JOINTS_0=j, WEIGHTS_0=w) for n in ("a", "b"))
    tip = g.node(False, name="tip", translation=[0, 0.5, 0])
    hip = g.node(name="hip", children=[tip])
    g.d["skins"] = [{"joints": [hip, tip], "skeleton": hip}]
    g.node(name="coat", mesh=a, skin=0)
    g.node(name="shirt", mesh=b, skin=0)
    g.animate("wave", tip, "rotation", [0, 1], [(0, 0, 0, 1), tuple(R90)])
    return g.b64()


INCLUDE = ["faces", "vertices", "tags", "seams", "shading", "modifiers", "bbox"]
KINDS = ["chair", "table", "stool", "barrel", "crate", "house", "fence", "lamp_post", "staircase",
         "bridge", "potion_bottle", "sword", "axe", "shield", "tree", "rock"]
OPTIONS = [
    dict(kind="chair", arms=True, seat_height=0.4), dict(kind="table", shape="round", segments=12),
    dict(kind="stool", shape="rect", legs=5, rungs=False), dict(kind="barrel", hoops=6, bulge=0.3, segments=64),
    dict(kind="crate", braces=False, size=[1, 0.5, 2]), dict(kind="house", floors=2, roof="hip", windows=3, chimney=False),
    dict(kind="fence", panels=5, pickets=0), dict(kind="lamp_post", segments=8), dict(kind="staircase", steps=5, rails=False),
    dict(kind="bridge", arch=0), dict(kind="potion_bottle", fill=0, segments=16), dict(kind="sword", segments=6),
    dict(kind="axe", double=True), dict(kind="shield", shape="heater"), dict(kind="tree", shape="cone", crowns=6, seed=4),
    dict(kind="tree", crowns=2, seed=9, size=[3, 3, 3]), dict(kind="rock", pieces=4, seed=2), dict(kind="house", roof="flat", door=False),
]
RIG = op("create_skeleton", name="rig", joints=[
    {"name": "low", "head": [0, -0.5, 0]}, {"name": "high", "parent": "low", "head": [0, 0, 0], "tail": [0, 0.5, 0]}])

# Seams and sharp marks on the open border and beside it.
BORDER = [[0, 1], [1, 2], [2, 3], [3, 4], [4, 9], [9, 14], [0, 5]]
MARKED = [grid("g", 4), op("mark_seam", object="g", edges=[*BORDER, [6, 7]]), op("mark_sharp", object="g", edges=[*BORDER[2:], [20, 21], [7, 12]])]

CASES = {
    # Transform keys and whole-object moves.
    "keys_stretch": [[cube("box"), *turn("box"), move("box", scale=[1, 3, 1])]],
    "keys_mirror": [[cube("box"), *turn("box"), move("box", translate=[1, 0, 0]), move("box", scale=[-1, 1, 1], pivot="origin")]],
    "keys_stretch_scale": [[cube("box"), key("grow", "box", 0, scale=[1, 1, 1]), key("grow", "box", 1, scale=[1, 2, 1]), move("box", scale=[2, 1, 1])]],
    "keys_stretch_slide": [[cube("box"), *slide("box"), move("box", scale=[1, 3, 1], rotate_deg=[0, 0, 30])]],
    "keys_stretch_sampled": [[cube("box"), *turn("box"), op("sample_action", action="turn", time=0.5), move("box", scale=[2, 1, 1])]],
    "keys_stretch_selection": [[cube("box"), *turn("box"), op("transform", object="box", scale=[1, 2, 1])]],
    "keys_moved": [[cube("box"), *turn("box"), move("box", translate=[3, 0, 0], rotate_deg=[0, 45, 0], scale=2)],
                   [key("turn", "box", 2, euler=[0, 0, 180])]],
    "keys_placed": [[cube("floor", size=[10, 0.2, 10]), cube("box", center=[0, 4, 0]), *turn("box"), op("place", object="box", on="floor"),
                     cube("post", center=[3, 0, 0]), op("align", object="box", to="post", axis="x")]],
    "keys_snapped": [[ball("ball"), cube("box", size=0.2, center=[3, 0.3, 0]), *turn("box"),
                      op("snap_to_surface", object="box", target="ball", align_normal=True)]],
    "keys_duplicate": [[cube("box"), *turn("box"), op("duplicate", object="box", name="twin", translate=[2, 0, 0], scale=[1, 2, 1]),
                        op("rename_object", object="box", name="first")], [*turn("twin", "other"), move("twin", scale=[1, 1, 3])]],
    "keys_deleted": [[cube("box"), *turn("box"), op("delete_object", object="box"), ball("box"), move("box", scale=[1, 2, 1])]],
    "keys_deleted_edited": [[cube("box"), cube("rest"), *turn("box"), op("delete_object", object="box")], [cube("box", size=2)],
                            [op("keyframe", action="turn", object="box", time=1, transform={"rotation": [0, 0, 0, 1]}, remove=True)],
                            [op("sample_action", action="turn", time=0)]],
    "keys_joined": [[cube("a"), cube("b", center=[2, 0, 0]), cube("c", center=[4, 0, 0]), *turn("a"), *slide("b"),
                     op("join", objects=["a", "b", "c"], name="b")], [move("b", scale=[1, 2, 1])], [key("slide", "b", 2, translation=[1, 1, 1])]],
    "keys_undo": [[cube("box"), *turn("box")], [op("checkpoint", name="c")], [move("box", scale=[1, 2, 1])], [op("undo")], [op("redo")],
                  [op("delete_object", object="box")], [op("undo")], [cube("late", center=[4, 0, 0])], [op("restore", name="c")], [move("box", scale=[3, 1, 1])]],
    "shape_keys_deleted": [[grid("face"), op("shape_key_add", object="face", name="up", value=0),
                            op("keyframe", action="talk", object="face", time=0, shape_keys={"up": 0}),
                            op("keyframe", action="talk", object="face", time=1, shape_keys={"up": 1}),
                            op("delete_object", object="face"), grid("face"), op("shape_key_add", object="face", name="up"),
                            op("keyframe", action="talk", object="face", time=1, shape_keys={"up": 1}, remove=True)]],
    # Files with node trees, animations and skins.
    "import_tree": [[op("import_gltf", data=scene_file())],
                    [op("extrude", object="left", faces=[0], distance=0.5), op("delete_faces", object="right", faces=[1]), move("lid", scale=[1, 2, 1])],
                    [op("duplicate", object="body", name="body2", translate=[0, 0, 4]), op("rename_object", object="lid", name="cap")]],
    "import_named": [[op("import_gltf", data=scene_file(), name="set")]],
    "import_moving": [[op("import_gltf", data=moving_file())], [move("free", scale=[1, 2, 1]), move("away", scale=[1, 2, 1]), move("kid", scale=[-1, 1, 1])]],
    "import_skinned": [[op("import_gltf", data=skinned_file())], [move("coat", translate=[1, 0, 0], scale=[1, 2, 1])],
                       [cube("post", center=[4, 0, 0]), op("align", object="shirt", to="post", axis="x")],
                       [op("pose", object="coat", rotations={"tip": [40, 0, 0]})]],
    # Asset props: other meshes, tags and materials than today's.
    "asset_kinds": [[op("asset", kind=k, center=[8 * i, 0, 0]) for i, k in enumerate(KINDS)]],
    "asset_options": [[op("asset", name="p%d" % i, center=[8 * i, 0, 0], rotate_deg=15 * i, **k) for i, k in enumerate(OPTIONS)]],
    "asset_edited": [[op("asset", kind="chair")], [op("extrude", object="chair", faces=[30], distance=0.05), op("delete_faces", object="chair", faces=[3, 4])],
                     [op("select", object="chair", select={"tag": "legs"}), op("extrude", object="chair", distance=0.01)],
                     [op("separate", object="chair", by="loose")]],
    "asset_loose": [[op("asset", kind="table")], [op("separate", object="table", by="loose")], [op("delete_object", object="table.4")],
                    [op("transform", object="table.3", vertices=[0, 1, 2, 3], translate=[0, 0.1, 0])]],
    "asset_decimated": [[op("asset", kind="rock")], [op("decimate", object="rock", triangles=20)], [op("asset", kind="barrel"), op("decimate", object="barrel", ratio=0.5)]],
    "asset_boolean": [[op("asset", kind="rock"), ball("hole", radius=0.3, center=[0, 0.6, 0]), op("boolean", object="rock", **{"with": "hole"}, mode="difference")],
                      [op("extrude", object="rock", faces=[60], distance=0.01)]],
    "asset_limits": [[op("set_limits", max_faces=200, max_total_faces=400), op("asset", kind="chair"), op("asset", kind="table", center=[3, 0, 0]),
                      op("asset", kind="crate", center=[6, 0, 0])]],
    "asset_materials": [[cube("bush"), op("set_material", object="bush", name="leaves", color=[0.1, 0.4, 0.1]), op("asset", kind="tree", center=[4, 0, 0]),
                         op("asset", kind="house", center=[12, 0, 0]), op("set_material", object="house", name="wood", color=[0.3, 0.1, 0.1])],
                        [op("separate", object="tree", by="material")], [op("uv_unwrap", object="house")]],
    "asset_undo": [[op("asset", kind="stool")], [op("asset", kind="lamp_post", center=[2, 0, 0])], [op("undo")], [op("subdivide", object="stool")],
                   [op("undo", steps=2)], [op("asset", kind="stool", legs=4)], [op("inset", object="stool", faces=[30], thickness=0.001)]],
    # Dissolve and bridge.
    "dissolve_border": [[grid("g", 4), op("dissolve", object="g", vertices=[2])], [op("extrude", object="g", faces=[0, 1], distance=0.2)]],
    "dissolve_border_ids": [[grid("g", 4), op("dissolve", object="g", vertices=[1, 2, 7])], [op("delete_faces", object="g", faces=[12])],
                            [op("transform", object="g", vertices=[2], translate=[0, 0.3, 0])]],
    "dissolve_faces": [[grid("g", 4), op("mark_seam", object="g", edges=[[0, 1], [1, 2]]), op("dissolve", object="g", faces=[0, 1, 4, 5])],
                       [op("dissolve", object="g", edges=[[17, 18]])], [op("extrude", object="g", faces=[2], distance=0.1)], [op("uv_unwrap", object="g")]],
    # 0.6.0 zeroes corner values along open borders and loses seams there.
    "dissolve_decimate": [[grid("g", 8), op("displace", object="g", noise={"seed": 7, "amplitude": 0.08, "frequency": 2}), op("dissolve", object="g", faces=[0, 1, 2])],
                          [op("decimate", object="g", triangles=3)], [op("extrude", object="g", faces=[2], distance=0.1)]],
    "dissolve_colors": [[grid("g", 4), op("paint_vertex_colors", object="g", color=[1, 0, 0]), op("dissolve", object="g", faces=[0, 1, 2, 3])],
                        [op("subdivide", object="g")]],
    "dissolve_from_uv": [[grid("g", 4), op("dissolve", object="g", faces=[0, 1, 2, 3])], [op("mark_seam", object="g", from_uv="uv0")]],
    "dissolve_marks_faces": [[*MARKED, op("dissolve", object="g", faces=[0, 1, 2, 3])]],
    "dissolve_marks_edges": [[*MARKED, op("dissolve", object="g", edges=[[1, 6], [8, 13]])]],
    "dissolve_marks_vertices": [[*MARKED, op("dissolve", object="g", vertices=[6, 18])], [op("dissolve", object="g", vertices=[0, 4, 1])]],
    "dissolve_marks_limited": [[*MARKED, op("transform", object="g", vertices=[12], translate=[0, 0, 0.3]), op("limited_dissolve", object="g", angle_deg=3)]],
    "dissolve_uv_layers": [[*MARKED, op("uv_lightmap", object="g"), op("paint_vertex_colors", object="g", gradient={"colors": [[1, 0, 0], [0, 0, 1]], "from": [0, -0.5, 0], "to": [0, 0.5, 0]}),
                            op("dissolve", object="g", faces=[0, 1, 4, 5])], [op("dissolve", object="g", edges=[[18, 23]])], [op("triangulate", object="g"), op("tris_to_quads", object="g")]],
    "dissolve_limited": [[grid("g", 5), op("transform", object="g", vertices=[12, 13], translate=[0, 0.4, 0]), op("limited_dissolve", object="g", angle_deg=10)],
                         [op("extrude", object="g", distance=0.1)], [op("asset", kind="crate", center=[4, 0, 0]), op("limited_dissolve", object="crate")]],
    "bridge_loops": [[op("create_primitive", kind="cylinder", name="c", segments=8, capped=False), op("create_primitive", kind="cylinder", name="d", segments=8, capped=False, center=[0, 3, 0]),
                      op("join", objects=["c", "d"], name="tube")], [op("bridge", object="tube", loops=[8, 16], cuts=2, twist=1)], [op("extrude", object="tube", faces=[20], distance=0.2)]],
    "bridge_uneven": [[op("create_primitive", kind="cylinder", name="c", segments=8, capped=False), op("create_primitive", kind="cylinder", name="d", segments=5, capped=False, center=[0, 3, 0]),
                       op("join", objects=["c", "d"], name="tube")], [op("bridge", object="tube", loops=[8, 16])], [op("fill", object="tube"), op("extrude", object="tube", faces=[15], distance=0.1)]],
    "bridge_faces": [[cube("box"), op("subdivide", object="box"), op("bridge", object="box", faces=[0, 23], cuts=1)], [op("triangulate", object="box")]],
    # Hair objects as operands of mesh commands.
    "hair_operands": [[ball("head"), op("hair_generate", object="head", name="hair", count=12, points=3, seed=1), grid("floor", 2, size_x=4, size_y=4, center=[0, -1, 0]),
                       op("uv_unwrap", object="floor")],
                      [op("bake_ao", object="floor", size=16, samples=4, occluders=["head", "hair"], image="ao")]],
    "hair_scene": [[ball("head"), op("uv_lightmap", object="head"), op("hair_generate", object="head", name="hair", count=12, points=3, seed=1),
                    op("check_contacts"), op("hair_interpolate", object="hair", name="more", count=20, points=3)]],
    "hair_guides": [[ball("head"), op("hair_generate", object="head", name="guides", count=4, points=3, seed=1), op("hair_generate", object="head", name="hair", count=20, points=3, seed=2),
                     op("hair_clump", object="hair", guides="guides"), op("set_visibility", object="guides", hidden=True)]],
    # Bakes, limits, names, modifiers, history.
    "bakes": [[cube("a"), cube("b", center=[0, 1.2, 0]), op("uv_unwrap", object="a"), op("bake_ao", object="a", size=16, samples=4),
               op("uv_lightmap", object="a"), op("uv_lightmap", object="b"),
               op("bake_lightmap", size=16, samples=2, bounces=1, lights=[{"type": "sun", "direction": [0, -1, 0], "strength": 3}])]],
    "limits": [[op("set_limits", max_faces=100, max_total_faces=130), cube("a"), op("subdivide", object="a", levels=2), cube("b", center=[2, 0, 0]),
                op("add_modifier", object="b", modifier={"type": "array", "count": 5, "offset": [1.5, 0, 0]})]],
    "names": [[cube("object"), cube("scene", center=[2, 0, 0]), cube("root", center=[4, 0, 0]), cube("Würfel 1/2", center=[6, 0, 0]), cube("a.b[0]", center=[8, 0, 0]),
               move("object", translate=[0, 1, 0]), op("rename_object", object="root", name="asset_iron_orm"), op("check_contacts", objects="*")],
              [op("generate_texture", name="asset_iron_orm", preset="metal", size=8, object="scene"), op("set_visibility", object="a.b[0]", hidden=True), op("export_stl")]],
    "modifiers": [[cube("a"), ball("cut", radius=0.6), op("add_modifier", object="a", modifier={"type": "boolean", "with": "cut", "mode": "difference"}),
                   op("add_modifier", object="a", modifier={"type": "mirror", "axis": "x"}), move("cut", translate=[0.3, 0.3, 0.3]), *turn("cut"), move("cut", scale=[1, 2, 1])],
                  [op("duplicate", object="a", name="a2", translate=[3, 0, 0]), op("apply_modifier", object="a", all=True), op("join", objects=["a2", "cut"], name="cut")]],
    "modifier_stack": [[cube("a"), ball("cut", radius=0.6, center=[0.3, 0.3, 0.3]), op("set_material", object="cut", name="red", color=[0.8, 0.1, 0.1], roughness=0.3),
                        op("set_modifiers", object="a", modifiers=[{"type": "boolean", "with": "cut", "mode": "difference"}, {"type": "bevel", "width": 0.02, "segments": 2, "angle_deg": 30},
                                                                   {"type": "mirror", "axis": "x"}, {"type": "array", "count": 2, "offset": [2, 0, 0]}]),
                        op("set_modifier", object="a", index=1, enabled=False), op("set_visibility", object="cut", hidden=True)]],
    "rigged": [[cube("arm"), op("subdivide", object="arm", levels=2), RIG, op("auto_weights", objects=["arm"], skeleton="rig"),
                op("keyframe", action="wave", skeleton="rig", time=0, joints={"high": {"euler": [0, 0, 0]}}), op("keyframe", action="wave", skeleton="rig", time=1, joints={"high": {"euler": [60, 0, 0]}})],
               [move("arm", translate=[1, 0, 0], scale=[1, 2, 1])], [cube("floor", size=[9, 0.2, 9], center=[0, -3, 0]), op("place", object="arm", on="floor")],
               [op("sample_action", action="wave", time=0.5), op("duplicate", object="arm", name="arm2")], [op("delete_object", object="arm")]],
}


# ---- what is in a session -------------------------------------------------

def fnv(raw):
    h = 0xCBF29CE484222325
    for b in raw:
        h = (h ^ b) * 0x100000001B3 & 0xFFFFFFFFFFFFFFFF
    return "%016x" % h


def ints(v):
    """Whole numbers: how many, and a hash."""
    return {"n": len(v), "hash": fnv(struct.pack("<%dI" % len(v), *v))}


def g7(x):
    return float("%.7g" % x)


def floats(v):
    """Numbers: how many, a hash of their f32 bits, their sum with a fixed
    weight in -1..1 for each place (what other machines can compare, whose
    last bits may differ), and the sum of their sizes (its tolerance)."""
    raw = struct.pack("<%df" % len(v), *v)
    v = struct.unpack("<%df" % len(v), raw)
    mixed = sum(x * ((i * 2654435761 & 0xFFFFFFFF) / 2147483648 - 1) for i, x in enumerate(v))
    return {"n": len(v), "bits": fnv(raw), "sum": g7(mixed), "size": g7(sum(map(abs, v)))}


def glb(path):
    raw = open(path, "rb").read()
    n = struct.unpack("<I", raw[12:16])[0]
    d = json.loads(raw[20:20 + n])
    data = raw[28 + n:]

    def view(i):
        v = d["bufferViews"][i]
        return data[v.get("byteOffset", 0):][:v["byteLength"]]

    def acc(i):
        a = d["accessors"][i]
        wide = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4, "MAT4": 16}[a["type"]]
        c, size = {5121: ("B", 1), 5123: ("H", 2), 5125: ("I", 4), 5126: ("f", 4)}[a["componentType"]]
        k = wide * a["count"]
        v = [0] * k
        if "bufferView" in a:
            v = list(struct.unpack("<%d%s" % (k, c), view(a["bufferView"])[a.get("byteOffset", 0):][:k * size]))
        if "sparse" in a:
            sp = a["sparse"]
            ic, isize = {5121: ("B", 1), 5123: ("H", 2), 5125: ("I", 4)}[sp["indices"]["componentType"]]
            at = struct.unpack("<%d%s" % (sp["count"], ic), view(sp["indices"]["bufferView"])[:sp["count"] * isize])
            to = struct.unpack("<%d%s" % (sp["count"] * wide, c), view(sp["values"]["bufferView"])[:sp["count"] * wide * size])
            for j, x in enumerate(at):
                v[x * wide:(x + 1) * wide] = to[j * wide:(j + 1) * wide]
        return floats(v) if c == "f" else ints(v)

    meshes = []
    for m in d.get("meshes", []):
        ps = [{"mode": p.get("mode", 4), "material": p.get("material"), "indices": acc(p["indices"]) if "indices" in p else None,
               "attributes": {k: acc(i) for k, i in p["attributes"].items()},
               "targets": [{k: acc(i) for k, i in t.items()} for t in p.get("targets", [])]} for p in m["primitives"]]
        meshes.append({"name": m.get("name"), "weights": m.get("weights"), "primitives": ps})
        # (Newer than the corpora of 0.6.0 and 0.7.0.)
        if "targetNames" in m.get("extras", {}):
            meshes[-1]["target_names"] = m["extras"]["targetNames"]
    clips = [{"name": a["name"], "channels": [
        {"target": c["target"], "interpolation": a["samplers"][c["sampler"]].get("interpolation"), "times": acc(a["samplers"][c["sampler"]]["input"]),
         "values": acc(a["samplers"][c["sampler"]]["output"])} for c in a["channels"]]} for a in d.get("animations", [])]
    return {"nodes": d["nodes"], "meshes": meshes, "clips": clips, "materials": d.get("materials", []), "textures": d.get("textures", []),
            "images": [{"name": i.get("name"), "bits": fnv(view(i["bufferView"]))} for i in d.get("images", [])],
            "skins": [{"joints": s["joints"], "binds": acc(s["inverseBindMatrices"])} for s in d.get("skins", [])]}


def detail(q, selection):
    """One object's own mesh, from `query`."""
    out = {"faces": ints([x for f in q["faces"] for x in (f["id"], len(f["vertices"]), *f["vertices"])]),
           "face_tags": fnv(";".join("%d:%s" % (f["id"], ",".join(f.get("tags", []))) for f in q["faces"]).encode()),
           "vertices": ints([v["id"] for v in q["vertices"]]), "positions": floats([x for v in q["vertices"] for x in v["position"]])}
    for k in ("tags", "seams", "shading", "modifiers", "bbox", "cage_bbox", "pose"):
        if k in q:
            out[k] = dict(q[k])
    for k in ("seams", "shading"):
        out[k]["edges"] = ints([x for e in out[k].get("edges", []) for x in e])
    out["selection"] = dict(selection, ids=ints(selection["ids"]))
    return out


def make(exe, version, here, cases, only=(), start={}, then={}):
    """Writes the files of `cases` and `expected.json` to `here`. For later
    corpora: `start` names the file a case goes on from, and `then` holds
    commands to give a copy of the finished file, to see what is left.
    After 0.6.0, the scene graph and the checkpoints are looked at too."""
    exe = os.path.abspath(exe)
    # Not its --version: the source tree calls itself like the last release
    # until the next one.
    if hashlib.sha256(open(exe, "rb").read()).hexdigest() != RELEASED[version]:
        sys.exit("%s is not the released meshforge %s for x86-64 Linux" % (exe, version))
    scene = version != "0.6.0"
    expected, bad = {}, []

    def look(t, mfs):
        """What the session at `mfs` holds."""
        def ask(cmds):
            r = subprocess.run([exe, "apply", "-", "--session", mfs, "--full"], input=json.dumps(cmds), capture_output=True, text=True, check=True, cwd=t)
            return json.loads(r.stdout)

        all_ = ask([op("query", include=["objects"]), op("query", include=["objects"])])["results"][0]
        objects = all_["query"]["objects"]
        info = json.loads(subprocess.run([exe, "info", mfs], capture_output=True, text=True, check=True, cwd=t).stdout)
        info = {"history": info["session"]["history"], "max_faces": info["session"]["max_faces"], "max_total_faces": info["session"]["max_total_faces"]}
        meshes = [o["name"] for o in objects if "strands" not in o and o.get("kind") not in ("empty", "camera", "light")]
        copies = [o["name"] for o in objects if o.get("kind") == "instances"]
        two = op("query", include=["objects"])  # (Always a list of results.)
        sel = ask([two] + [op("query", object=n, include=["selection"]) for n in meshes])["results"][1:]
        # `query` lists the selected faces if there are any: ask a copy
        # of the file with nothing selected.
        own, mfs = mfs, os.path.join(t, "copy.mfs")
        open(mfs, "w").write(open(own).read())
        ask([two] + [op("select", object=n, select={"none": True}) for n in meshes if n not in copies])
        q = ask([two] + [op("query", object=n, limit=10000000, include=INCLUDE) for n in meshes])["results"][1:]
        mfs = own
        out = {"info": info, "objects": all_["query"],
               "own": {n: detail(x["query"], y["query"]["selection"]) for n, x, y in zip(meshes, q, sel)}}
        if scene:
            names = [o["name"] for o in objects if "strands" not in o]
            r = ask([two, op("list_checkpoints")] + [op("query", object=n, include=["transform"]) for n in names])["results"]
            out["checkpoints"] = [[c["name"], c["objects"]] for c in r[1]["checkpoints"]["list"]]
            out["nodes"] = {n: x["query"]["node"] for n, x in zip(names, r[2:])}
        export = op("export_glb", include_hidden=True, max_influences=8, path="o.glb")
        ask([export, op("query")])
        out["glb"] = glb(os.path.join(t, "o.glb"))
        if any(x["query"]["modifiers"]["stack"] for x in q):
            ask([dict(export, apply_modifiers=False), op("query")])
            out["cage_glb"] = glb(os.path.join(t, "o.glb"))
        return out

    def run(t, mfs, batch):
        r = subprocess.run([exe, "apply", "-", "--session", mfs], input=json.dumps(batch), capture_output=True, text=True, cwd=t)
        if r.returncode:
            raise RuntimeError(r.stderr[:600])

    for name, batches in cases.items():
        if only and name not in only:
            continue
        with tempfile.TemporaryDirectory() as t:
            mfs = os.path.join(t, name + ".mfs")
            if name in start:
                open(mfs, "w").write(open(os.path.join(here, start[name])).read())
            try:
                for b in batches:
                    run(t, mfs, b)
                out = look(t, mfs)
                if name in then:
                    later = os.path.join(t, "then.mfs")
                    out["then"] = []
                    for b in then[name]:
                        open(later, "w").write(open(mfs).read())
                        run(t, later, b)
                        out["then"].append({"run": b, "holds": look(t, later)})
            except (RuntimeError, subprocess.CalledProcessError, KeyError) as e:
                bad.append(name)
                print("%s: %r %s" % (name, e, (getattr(e, "stderr", "") or "")[:600]))
                continue
            expected[name] = out
            open(os.path.join(here, name + ".mfs"), "w").write(open(mfs).read())
    if bad:
        sys.exit("not made: " + ", ".join(bad))
    if not only:
        with open(os.path.join(here, "expected.json"), "w") as f:
            f.write("{\n" + ",\n".join(json.dumps(k) + ":" + json.dumps(v, separators=(",", ":")) for k, v in expected.items()) + "\n}\n")
    print("%d cases" % len(expected))


if __name__ == "__main__":
    make(sys.argv[1], "0.6.0", HERE, CASES, sys.argv[2:])
