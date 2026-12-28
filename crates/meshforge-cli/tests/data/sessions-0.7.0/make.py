#!/usr/bin/env python3
"""Makes the session files here with the real meshforge 0.7.0.

    python3 make.py path/to/meshforge-0.7.0

As ../sessions-0.6.0/make.py, whose code it uses: what 0.7.0 added or
changed. tests/sessions_070.rs opens each file with the current program and
compares. Only our own generated shapes.
"""
import base64
import importlib.util
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("make_060", os.path.join(HERE, "../sessions-0.6.0/make.py"))
old = importlib.util.module_from_spec(spec)
spec.loader.exec_module(old)
op, cube, grid, ball, key, turn, slide, move = old.op, old.cube, old.grid, old.ball, old.key, old.turn, old.slide, old.move


def tube(name, n, y=0, **k):
    return op("create_primitive", kind="cylinder", name=name, segments=n, capped=False, center=[0, y, 0], **k)


def two_tubes(a, b):
    return [tube("c", a), tube("d", b, 3), move("d", rotate_deg=[0, 0, 40]), op("join", objects=["c", "d"], name="tube")]


def put(obj, **k):
    return op("set_transform", object=obj, **k)


PLY = """ply
format ascii 1.0
element vertex 5
property float x
property float y
property float z
property uchar red
property uchar green
property uchar blue
element face 2
property list uchar int vertex_indices
end_header
0 0 0 255 0 0
1 0 0 0 255 0
1 1 0 0 0 255
0 1 0 255 255 0
2 0.5 0.3 9 9 9
4 0 1 2 3
3 1 4 2
"""


def names_file(turned=False):
    """What `import_gltf` of 0.7.0 mixed up: nodes that share a mesh, below
    others and in another order than they hang, with repeated names, none, or
    one that looks like a changed one; a skinned mesh and keys among them."""
    g = old.Gltf()
    box, tet = g.mesh("box", old.BOX), g.mesh("tet", old.TET)
    n = 8
    j, w = g.acc([(0, 0, 0, 0)] * n, "VEC4", "B", 5121), g.acc([(1, 0, 0, 0)] * n, "VEC4", "f", 5126)
    skin = g.mesh("skin", old.BOX, JOINTS_0=j, WEIGHTS_0=w)
    lid = g.node(False, name="lid", mesh=tet, translation=[0, 1, 0])
    body = g.node(False, name="body", mesh=box, translation=[1, 0, 0], children=[lid])
    a = g.node(False, name="a", mesh=box, translation=[0, 0, 2])
    prop = dict(name="prop", translation=[10, 0, 0], children=[body, a])
    if not turned:
        g.node(**prop)
    g.node(name="left", mesh=box, translation=[-3, 0, 0])
    g.node(name="a", mesh=box, translation=[-5, 0, 0])
    g.node(name="a.1", mesh=tet, translation=[-7, 0, 0])
    g.node(mesh=box, translation=[-9, 0, 0])
    g.node(name="box", mesh=tet, translation=[-11, 0, 0])
    if turned:
        g.node(**prop)
    hip = g.node(name="hip")
    g.d["skins"] = [{"joints": [hip], "skeleton": hip}]
    g.node(name="coat", mesh=skin, skin=0)
    g.node(name="vest", mesh=skin, skin=0)
    free = g.node(name="wheel", mesh=box, translation=[0, 0, 20])
    g.animate("go", free, "translation", [0, 1], [(0, 0, 20), (0, 1, 22)])
    return g.b64()


GROUND = [grid("ground", 4, size_x=6, size_y=6), move("ground", rotate_deg=[-90, 0, 0]),
          op("create_primitive", kind="ico_sphere", name="rock", radius=0.1, subdivisions=1),
          op("create_primitive", kind="cone", name="bush", radius=0.15, height=0.4, segments=6), op("set_origin", object="bush", to="bottom")]
KINDS = [*old.KINDS, "treasure_chest", "lantern", "boat", "market_stall", "well"]
FAR = ["chair", "table", "stool", "barrel", "crate", "house", "fence", "lamp_post", "staircase", "bridge", "shield",
       "treasure_chest", "lantern", "market_stall", "well"]
SEEDS = [dict(kind="tree", seed=5), dict(kind="tree", seed=6, shape="pine", crowns=5), dict(kind="tree", seed=7, shape="palm"),
         dict(kind="tree", seed=5, size=[2, 4, 2]), dict(kind="rock", seed=9), dict(kind="rock", seed=9, pieces=3),
         dict(kind="market_stall", seed=4), dict(kind="well", seed=4, segments=16)]
FALLOFFS = ["smooth", "sphere", "root", "inverse_square", "sharp", "linear", "constant"]
SAVES = [[cube("a"), cube("b", center=[3, 0, 0]), op("parent", objects=["b"], to="a")], [op("checkpoint", name="first")],
         [put("a", rotate_deg=[0, 30, 0])], [op("extrude", object="b", faces=[1], distance=0.4)], [op("checkpoint", name="second")],
         [op("scatter", objects="b", on="a", name="bits", count=5, seed=2, scale=[0.1, 0.2])], [op("delete_object", object="a")]]
MARKED = [grid("g", 6), op("set_material", object="g", name="red", color=[1, 0, 0], faces=list(range(9))),
          op("mark_seam", object="g", edges=[[3, 10], [10, 17]]), op("mark_sharp", object="g", edges=[[22, 23], [23, 24]])]



def mod(obj, _type, **k):
    return op("add_modifier", object=obj, modifier=dict(type=_type, **k))


def upper(axis=1, at=0.01):
    """The vertices past `at` on an axis."""
    lo = [-99, -99, -99]
    lo[axis] = at
    return {"in_box": {"min": lo, "max": [99, 99, 99]}, "domain": "vertices"}


# A scene with something of everything a checkpoint has to keep.
FULL = [cube("a"), op("set_material", object="a", name="paint", color=[0.8, 0.1, 0.1]), mod("a", "bevel", width=0.05, segments=2), ball("head", center=[3, 0, 0]),
        op("hair_generate", object="head", name="hair", count=9, points=4, seed=3), op("shape_key_add", object="head", name="wide", value=0.5),
        *turn("a"), cube("arm", center=[0, 3, 0]), old.RIG, op("vertex_group_assign", object="arm", group="low", skeleton="rig"),
        op("add_empty", name="root"), op("parent", objects=["a"], to="root"), op("select", object="a", select={"faces_facing": [0, 1, 0]})]
CHANGED = [op("set_material", object="a", name="paint", color=[0.1, 0.1, 0.8]), op("set_modifier", object="a", index=0, set={"segments": 4}), op("hair_trim", object="hair", factor=0.5),
           op("shape_key_set", object="head", name="wide", value=1, rename="broad"), op("delete_action", action="turn"), op("vertex_group_assign", object="arm", group="high", weight=0.5, mode="add"),
           op("unparent", objects="a"), op("set_visibility", object="arm", hidden=True), op("extrude", object="a", faces=[2], distance=0.3), op("delete_object", object="root")]

CASES = {
    # The scene tree.
    "tree_parents": [[op("add_empty", name="cart", translate=[0, 0.5, 0], rotate_deg=[0, 20, 0]), cube("bed", size=[2, 0.2, 1]), ball("load", radius=0.3, center=[0, 1, 0])],
                     [op("parent", objects=["bed"], to="cart"), op("parent", objects=["load"], to="bed", keep_world=False)],
                     [put("cart", translate=[2, 0, 0], rotate_deg=[10, 90, 0], scale=[1, 2, 1]), put("load", translate=[0, 0.4, 0], rotate_deg=[0, 0, 45])],
                     [put("bed", quaternion=[0, 0, 0.38268343, 0.92387953], space="world"), op("extrude", object="load", faces=[5], distance=0.1)],
                     [op("rename_object", object="cart", name="wagon"), op("collection", name="props", objects=["bed", "wagon"]), op("collection", name="round", objects=["load"])]],
    "tree_loosened": [[cube("a"), cube("b", center=[2, 0, 0]), cube("c", center=[4, 0, 0]), cube("d", center=[6, 0, 0])],
                      [op("parent", objects=["b", "c"], to="a"), op("parent", objects=["d"], to="c"), put("a", rotate_deg=[0, 0, 30], translate=[0, 1, 0])],
                      [op("unparent", objects="b"), op("unparent", objects="d", keep_world=False)], [op("delete_object", object="a")],
                      [op("collection", name="x", objects="*"), op("collection", name="x", objects=["b"], action="remove")]],
    "tree_origins": [[cube("box", center=[1, 2, 3]), ball("ball", center=[-2, 0, 0]), op("parent", objects=["ball"], to="box")],
                     [op("set_origin", object="box", to="bottom"), op("set_origin", object="ball", to=[-2, 0.5, 0])], [put("box", rotate_deg=[0, 45, 0], scale=1.5), put("ball", rotate_deg=[90, 0, 0])],
                     [op("set_origin", object="box", to="centroid", reset_axes=True), op("transform", object="box", faces=[1], translate=[0, 0.3, 0])],
                     [cube("floor", size=[20, 0.2, 20], center=[0, -4, 0]), op("place", object="box", on="floor")]],
    "tree_views": [[cube("box"), op("set_camera", name="shot", translate=[3, 2, 4], look_at=[0, 0.5, 0], fov_deg=40), op("set_camera", name="flat", projection="orthographic", height=3, aspect=1.5)],
                   [op("set_light", name="lamp", kind="spot", translate=[0, 3, 0], look_at=[0, 0, 0], intensity=300, angle_deg=50, blend=0.3), op("set_light", name="sun", kind="sun", rotate_deg=[-50, 20, 0], color=[1, 0.9, 0.7])],
                   [op("parent", objects=["shot", "lamp"], to="box"), put("box", translate=[1, 0, 0], rotate_deg=[0, 90, 0])], [op("set_light", name="lamp", intensity=80), op("duplicate", object="sun", name="moon")]],
    # Linked duplicates.
    "linked_all": [[cube("chair"), op("duplicate", object="chair", name="chair.1", linked=True, translate=[1.5, 0, 0]), op("duplicate", object="chair", name="chair.2", linked=True, translate=[3, 0, 0], rotate_deg=[0, 40, 0])],
                   [op("extrude", object="chair.1", faces=[2], distance=0.3)], [op("make_single_user", objects="chair.2"), op("delete_faces", object="chair.2", faces=[0])],
                   [op("inset", object="chair", faces=[1], thickness=0.1), op("delete_object", object="chair")]],
    "linked_single": [[ball("a"), op("duplicate", object="a", name="b", linked=True, on_edit="single_user", translate=[2, 0, 0]), op("duplicate", object="a", name="c", linked=True, on_edit="single_user", translate=[4, 0, 0])],
                      [op("extrude", object="b", faces=[4], distance=0.2)], [op("set_linked_edit", object="a", on_edit="all"), op("extrude", object="c", faces=[9], distance=0.2)]],
    # Scatter: same seeds, same places.
    "scatter_count": [[*GROUND, op("scatter", objects=["rock"], on="ground", name="stones", count=24, seed=11, scale=[0.5, 1.5], tilt_deg=[0, 20], offset=0.05)],
                      [op("transform", object="rock", faces=[0], translate=[0, 0.05, 0]), put("stones", translate=[0, 1, 0], rotate_deg=[0, 30, 0])]],
    "scatter_poisson": [[*GROUND, op("scatter", objects=["rock", "bush"], on="ground", name="plants", density=2, min_distance=0.6, weights=[1, 3], scale=[0.7, 1.2], seed=3)],
                        [op("make_single_user", objects="plants/bush"), op("extrude", object="plants/bush", faces=[0], distance=0.1)], [op("delete_object", object="ground")]],
    "scatter_where": [[*GROUND, op("vertex_group_add", object="ground", group="wet"),
                       op("vertex_group_assign", object="ground", group="wet", weight=0.7, select={"in_box": {"min": [-9, -9, -9], "max": [0.1, 9, 9]}, "domain": "vertices"})],
                      [op("scatter", objects="bush", on="ground", name="reeds", count=20, vertex_group="wet", align_normal=0.5, spin_deg=[0, 90])],
                      [op("scatter", objects="rock", on="ground", name="row", count=9, faces=[0, 1, 2], output="mesh", seed=4), cube("die"), op("scatter", objects="rock", on="die", name="top", count=6, tag="top")]],
    # Transform keys and skeletons move along.
    "keys_move_along": [[cube("box"), *turn("box"), move("box", translate=[3, 0, 0], rotate_deg=[0, 45, 0], scale=2)], [key("turn", "box", 2, euler=[0, 0, 180])],
                        [cube("floor", size=[20, 0.2, 20], center=[0, -4, 0]), op("place", object="box", on="floor")], [op("sample_action", action="turn", time=0.5)]],
    "keys_own_axes": [[cube("body"), cube("wheel", size=0.4, center=[1, -0.5, 0]), op("set_origin", object="wheel", to="bbox_center"), op("parent", objects=["wheel"], to="body")],
                      [key("roll", "wheel", 0, euler=[0, 0, 0]), key("roll", "wheel", 1, euler=[120, 0, 0]), *slide("body", "go")], [put("body", translate=[0, 2, 0], rotate_deg=[0, 90, 0])],
                      [move("wheel", translate=[0, 0, 0.5])]],
    "keys_go_with_objects": [[cube("a"), cube("b", center=[2, 0, 0]), *turn("a"), *slide("b")], [op("delete_object", object="a")], [cube("a")], [cube("c", center=[4, 0, 0]), op("join", objects=["b", "c"], name="d")]],
    "skeleton_moves_along": [[op("import_gltf", data=old.skinned_file())], [op("duplicate", object="coat", name="spare")], [move("coat", translate=[1, 0, 0], rotate_deg=[0, 30, 0])],
                             [op("delete_object", object="spare"), op("delete_object", object="shirt"), put("coat", translate=[0, 0, 2], rotate_deg=[0, 90, 0])], [op("sample_action", action="wave", time=0.5)]],
    "skeleton_rigid": [[cube("arm"), op("subdivide", object="arm", levels=1), old.RIG, op("auto_weights", objects=["arm"], skeleton="rig"),
                        op("keyframe", action="wave", skeleton="rig", time=0, joints={"high": {"euler": [0, 0, 0]}}), op("keyframe", action="wave", skeleton="rig", time=1, joints={"high": {"euler": [60, 0, 0]}})],
                       [move("arm", translate=[1, 0, 0], rotate_deg=[0, 0, 20])], [op("add_empty", name="root"), op("parent", objects=["arm"], to="root"), put("root", translate=[0, 3, 0], scale=2)],
                       [move("arm", scale=[1, 2, 1])]],
    # Animals and cars.
    "animal_dog": [[op("animal", species="dog", leg_length=0.3, ear_shape="pointed", coat="#3b2a22", name="rex")], [put("rex", translate=[1, 0, 2], rotate_deg=[0, 60, 0], scale=1.2)],
                   [op("duplicate", object="rex", name="bo", translate=[1, 0, 0])]],
    "animal_cat_fox": [[op("animal", species="cat", pattern="stripes", seed=8, height=0.3, tail_curl=0.7), op("animal", species="fox", pattern="patches", seed=2, muzzle_length=0.9, ear_size=1.4)],
                       [op("transform", object="fox", target="object", translate=[1, 0, 0])]],
    "vehicle": [[op("vehicle", color="yellow", roof_rack=True, spoiler=True, spare_wheel=True, wheel_size=1.1, seed=3, name="taxi")],
                [key("roll", "taxi_wheel_rear_left", 0, euler=[0, 0, 0]), key("roll", "taxi_wheel_rear_left", 1, euler=[90, 0, 0])],
                [put("taxi_body", translate=[3, 0, 0], rotate_deg=[0, 45, 0]), op("vehicle", far=True, cabin_height=1.2, ride_height=1.5)]],
    # Textured props, by seed.
    "asset_kinds": [[op("asset", kind=k, center=[8 * i, 0, 0]) for i, k in enumerate(KINDS)]],
    "asset_seeds": [[op("asset", name="p%d" % i, center=[8 * i, 0, 0], rotate_deg=15 * i, **k) for i, k in enumerate(SEEDS)]],
    "asset_flat": [[op("asset", kind=k, center=[8 * i, 0, 0], textures=False) for i, k in enumerate(["house", "tree", "treasure_chest", "rock"])]],
    "asset_far": [[op("asset", kind=k, center=[8 * i, 0, 0], far=True) for i, k in enumerate(FAR)]],
    "asset_edited": [[cube("plank", center=[-2, 0, 0]), op("set_material", object="plank", name="wood", color=[0.5, 0.2, 0.1]), op("asset", kind="treasure_chest", open=70)], [op("separate", object="treasure_chest", by="material")],
                     [op("asset", kind="barrel", hoops=3, segments=24, center=[2, 0, 0]), op("decimate", object="barrel", ratio=0.5), op("extrude", object="barrel", faces=[7], distance=0.02)],
                     [op("set_material", object="barrel", name="wood", color=[0.2, 0.5, 0.1])]],
    "textures": [[cube("c%d" % i, center=[2 * i, 0, 0]), op("generate_texture", preset=p, size=64, seed=i, object="c%d" % i)]
                 for i, p in enumerate(["wood_grain", "bark", "leaves", "roof_tiles", "leather", "glass", "plaster", "iron", "rock", "masonry"])],
    # Edge tools.
    "slides": [[grid("p", 4, size_x=4, size_y=4), op("transform", object="p", vertices=[12, 13], translate=[0, 0, 0.4]), op("edge_slide", object="p", edges=[[2, 7], [7, 12], [12, 17], [17, 22]], factor=0.5, toward=[1, 0, 0])],
               [op("edge_slide", object="p", edges=[[5, 6], [6, 7], [7, 8], [8, 9]], factor=-0.3, even=True, flipped=True)],
               [cube("w"), op("vertex_slide", object="w", edges=[[2, 0], [6, 4]], factor=0.3), op("vertex_slide", object="w", vertices=[1], toward=[0, 1, 0], factor=0.25, even=True)],
               [op("extrude", object="p", faces=[5], distance=0.2)]],
    "proportional": [[grid(f, 6, size_x=4, size_y=4, center=[5 * i, 0, 0]), op("transform", object=f, vertices=[24], translate=[0, 0, 0.6], rotate_deg=[0, 0, 270], scale=1.3, proportional={"radius": 1.5, "falloff": f, "connected": i % 2 == 1})]
                     for i, f in enumerate(FALLOFFS)],
    "bridge_cuts": [[*two_tubes(8, 8), op("bridge", object="tube", loops=[8, 16], cuts=3, interpolation="path", smoothness=0.8, twist=1)], [op("extrude", object="tube", faces=[20], distance=0.2)]],
    "bridge_uneven_cuts": [[*two_tubes(8, 5), op("bridge", object="tube", loops=[8, 16], cuts=2, interpolation="surface", profile=0.4, profile_shape="sphere")], [op("triangulate", object="tube")]],
    "bridge_chains": [[grid("belt", 6, size_x=6, size_y=2), op("bridge", object="belt", chains=[[0, 42], [6, 48]], cuts=6, interpolation="surface")]],
    "bridge_merge": [[*two_tubes(8, 8), op("bridge", object="tube", loops=[8, 16], merge=True, merge_at=0.25)], [op("fill", object="tube")]],
    "dissolve": [[grid("g", 4), op("mark_seam", object="g", edges=[[0, 1], [1, 2]]), op("dissolve", object="g", vertices=[2, 5])], [op("dissolve", object="g", faces=[8, 9])],
                 [op("extrude", object="g", faces=[3], distance=0.2)], [op("uv_unwrap", object="g")]],
    "dissolve_delimit": [[*MARKED, op("limited_dissolve", object="g", delimit=["material", "seam", "sharp"])], [op("extrude", object="g", distance=0.1)]],
    # Cuts whose loops touch, cross a hollow, and leave one side.
    "bisect_fill": [[op("create_primitive", kind="torus", name="ring", radius=0.5, minor_radius=0.2, segments=16, rings=8), op("bisect", object="ring", point=[0.3, 0, 0], normal=[1, 0, 0], clear_outer=True, fill=True)],
                    [op("inset", object="ring", thickness=0.01)],
                    [op("create_primitive", kind="torus", name="tilted", radius=0.5, minor_radius=0.2, segments=16, rings=8, center=[2, 0, 0]), op("bisect", object="tilted", point=[2, 0, 0], normal=[0.4, 1, 0], clear_inner=True, fill=True)],
                    [op("extrude", object="tilted", distance=0.1), ball("egg", center=[4, 0, 0]), op("bisect", object="egg", point=[4, 0.1, 0], normal=[0.1, 1, 0.2])]],
    "ply": [[op("import_ply", data=base64.b64encode(PLY.encode()).decode(), name="scan", z_up=True)], [op("solidify", object="scan", thickness=0.1)]],
    # Node trees in files, kept or not.
    "import_tree": [[op("import_gltf", data=old.scene_file())], [op("extrude", object="right", faces=[0], distance=0.5), put("prop", rotate_deg=[0, 30, 0])], [move("row", translate=[1, 0, 0])]],
    "import_moving": [[op("import_gltf", data=old.moving_file())], [move("free", translate=[1, 2, 1]), move("away", rotate_deg=[0, 0, 90])]],
    "import_flat": [[op("import_gltf", data=old.scene_file(), keep_nodes=False, name="set")]],
    "import_names": [[op("import_gltf", data=names_file())], [op("extrude", object="body", faces=[0], distance=0.5), move("a", translate=[0, 1, 0]), op("rename_object", object="body.1", name="found")],
                     [op("import_gltf", data=names_file(), name="set"), put("set/body", translate=[0, 8, 0], space="world")], [op("sample_action", action="go", time=0.5)]],
    "import_names_turned": [[op("import_gltf", data=names_file(True))], [move("a", translate=[0, 1, 0]), op("delete_object", object="a.1")], [op("import_gltf", data=names_file(True), keep_nodes=False)]],
    # Modifiers, whose stack and cage are looked at too.
    "modifiers_linked": [[cube("a"), op("duplicate", object="a", name="b", linked=True, on_edit="single_user", translate=[2, 0, 0]), op("duplicate", object="a", name="c", linked=True, translate=[4, 0, 0], rotate_deg=[0, 30, 0])],
                         [op("set_linked_edit", object="b", on_edit="single_user"), mod("b", "array", count=3, offset=[0, 1.5, 0])], [op("make_single_user", objects="c"), mod("c", "bevel", width=0.1, segments=2)],
                         [op("set_modifier", object="c", index=0, set={"width": 0.2}), op("extrude", object="a", faces=[1], distance=0.2)], [op("duplicate", object="b", name="d", translate=[0, 0, 4]), op("extrude", object="b", faces=[2], distance=0.1)]],
    "modifiers_parented": [[cube("cart", size=[2, 0.4, 1]), ball("hole", radius=0.3, center=[0.5, 0, 0]), op("parent", objects=["hole"], to="cart")],
                           [mod("cart", "boolean", **{"with": "hole"}, mode="difference"), mod("cart", "mirror", axis="x"), op("set_visibility", object="hole", hidden=True)],
                           [put("cart", translate=[0, 2, 0], rotate_deg=[0, 40, 0], scale=[1, 2, 1])], [put("hole", translate=[0.7, 0, 0.2])],
                           [mod("hole", "smooth", factor=0.5, repeat=2), op("move_modifier", object="cart", to=0, **{"from": 1}), op("set_modifier", object="cart", index=0, enabled=False)]],
    "modifiers_deform": [[cube("bar", size=[0.4, 0.4, 3]), op("subdivide", object="bar", levels=2), mod("bar", "simple_deform", mode="twist", axis="z", angle_deg=90),
                          mod("bar", "lattice", resolution=[3, 3, 3], points=[{"index": [1, 1, 2], "offset": [0.4, 0, 0.2]}]), mod("bar", "wave", height=0.05, width=0.3, narrowness=4, time=12, along_normals=True)],
                         [ball("core", center=[3, 0, 0]), tube("wrap", 12, radius=0.9, height=0.5), op("transform", object="wrap", target="object", translate=[3, 0, 0]), mod("wrap", "shrinkwrap", target="core", offset=0.02), mod("wrap", "solidify", thickness=0.05)],
                         [cube("cage", center=[6, 0, 0]), mod("cage", "subdivide", levels=1), mod("cage", "wireframe", thickness=0.05), cube("drop", center=[9, 0, 0]), mod("drop", "subdivide", levels=2), mod("drop", "cast", shape="sphere", factor=0.7, center=[9, 0, 0]), mod("drop", "weld", distance=0.1)],
                         [move("core", translate=[0, 0.2, 0], scale=1.1), op("apply_modifier", object="bar", index=0)]],
    # Hair, its surface, and what is made of it.
    "hair_groom": [[ball("head"), op("hair_generate", object="head", name="guides", count=8, points=5, seed=4, length=0.4), op("hair_interpolate", object="guides", name="hair", count=30, guides=3, seed=5)],
                   [op("hair_trim", object="hair", factor=0.8, random=0.3, seed=1), op("hair_frizz", object="hair", distance=0.02, seed=2), op("hair_clump", object="hair", factor=0.6, tip_spread=0.01)],
                   [op("hair_comb", object="hair", direction=[0, -1, 0.3], amount=0.7), op("hair_curl", object="guides", radius=0.02, frequency=3, subdivision=1), op("hair_smooth", object="hair", iterations=3)],
                   [op("hair_straighten", object="hair", amount=0.4), op("hair_set_attributes", object="hair", radius=0.004, tip_radius=0.001, color=[0.3, 0.1, 0.05]),
                    op("hair_stroke", object="hair", brush="comb", points=[[0, 0.5, 0.1], [0.3, 0.4, 0]], radius=0.4)]],
    "hair_moved": [[ball("head"), op("add_empty", name="neck", translate=[0, -0.5, 0]), op("hair_generate", object="head", name="hair", count=20, points=4, seed=6), op("parent", objects=["head"], to="neck")],
                   [put("neck", translate=[1, 0, 0], rotate_deg=[0, 0, 40])], [op("hair_generate", object="head", name="more", count=10, points=3, seed=7), op("duplicate", object="head", name="twin", translate=[3, 0, 0])],
                   [op("rename_object", object="head", name="skull"), op("set_visibility", object="more", hidden=True)], [op("hair_trim", object="hair", length=0.05)]],
    "hair_made": [[ball("head"), op("hair_generate", object="head", name="hair", count=40, points=5, seed=8), op("hair_cards", object="hair", cards=[8, 3], max_segments=[4])],
                  [op("hair_fur", object="head", layers=3, length=0.05, texture={"size": 32}), op("extrude", object="hair_cards_lod1", faces=[0], distance=0.01)]],
    # Shape keys, and actions that go.
    "shape_keys": [[ball("face"), op("duplicate", object="face", name="grin", scale=[1.2, 0.9, 1]), op("shape_key_add", object="face", name="smile", from_object="grin", value=0.7), op("delete_object", object="grin")],
                   [op("shape_key_add", object="face", name="more", **{"from": "mix"}, relative_to="smile", slider_max=2, value=1.5), op("transform", object="face", vertices=[3, 4, 5], translate=[0.1, 0.1, 0]),
                    op("shape_key_mirror", object="face", name="smile", new_name="left")],
                   [op("shape_key_set", object="face", name="left", value=0.3, rename="right"), op("shape_key_set", object="face", name="more", mute=True), move("face", translate=[1, 0, 0], rotate_deg=[0, 90, 0])],
                   [op("keyframe", action="talk", object="face", time=t, shape_keys={"smile": t, "right": 1 - t}) for t in (0, 1)], [op("subdivide", object="face")]],
    "actions_deleted": [[cube("box"), *turn("box"), *slide("box"), *turn("box", "other")], [op("delete_action", action="turn"), move("box", translate=[2, 0, 0], rotate_deg=[0, 90, 0])],
                        [*turn("box"), op("delete_action", action="slide")], [op("undo")], [op("delete_action", action="other")],
                        [cube("still", center=[0, 3, 0]), *turn("still", "last"), op("delete_action", action="last"), move("still", scale=[1, 3, 1])]],
    # Whole objects with a skeleton, lined up and stood on a surface.
    "skinned_align": [[op("import_gltf", data=old.skinned_file()), cube("post", center=[4, 1, 0])], [op("align", object="coat", to="post", axis="x"), op("align", object="shirt", to="post", axis="y", mode="min", target_mode="max", offset=0.1)],
                      [op("sample_action", action="wave", time=0.5)]],
    "skinned_snap": [[op("import_gltf", data=old.skinned_file()), op("delete_object", object="shirt"), ball("hill", radius=2, center=[6, 0, 0])], [op("snap_to_surface", object="coat", target="hill", align_normal=True, offset=0.1)],
                     [op("pose", object="coat", rotations={"tip": [30, 0, 0]}), put("hill", translate=[0, 1, 0])], [op("snap_to_surface", object="coat", target="hill", anchor="center")]],
    "dissolve_delimit_uv": [[cube("b"), op("subdivide", object="b", levels=2), op("uv_unwrap", object="b"), op("limited_dissolve", object="b", delimit=["uv"])],
                            [grid("n", 6, center=[4, 0, 0]), op("transform", object="n", vertices=[24, 25], translate=[0, 0, 0.5]), op("paint_vertex_colors", object="n", color=[1, 0, 0], faces=[0, 1, 2]), op("limited_dissolve", object="n", delimit=["normal", "uv"], angle_deg=8)],
                            [op("extrude", object="b", faces=[0], distance=0.2), op("extrude", object="n", distance=0.1)]],
    # Vertex groups: joints' in the file's weights, a layer in the hair it steers.
    "vertex_groups": [[cube("arm"), op("subdivide", object="arm", levels=2), old.RIG, op("vertex_group_assign", object="arm", group="low", skeleton="rig"), op("vertex_group_assign", object="arm", group="high", weight=0.6, select=upper())],
                      [op("vertex_group_add", object="arm", group="mask"), op("vertex_group_assign", object="arm", group="mask", weight=0.9, select=upper(0)), op("weights_smooth", object="arm", group="mask", repeat=2)],
                      [op("vertex_group_rename", object="arm", group="mask", to="fur"), op("vertex_group_assign", object="arm", group="high", weight=0.2, mode="subtract", select=upper(1, 0.4)), op("weights_normalize", object="arm")],
                      [op("hair_generate", object="arm", name="hair", count=40, points=3, seed=9, vertex_group="fur", length_group="fur")], [op("vertex_group_remove_from", object="arm", group="high", select=upper(2)), move("arm", translate=[2, 0, 0], rotate_deg=[0, 0, 30])]],
    # Checkpoints and history.
    "checkpoints": [*SAVES, [op("restore", name="first")], [cube("late", center=[0, 5, 0])], [op("drop_checkpoint", name="first")]],
    "history": [*SAVES, [op("undo", steps=3)], [op("redo")]],
    "checkpoint_contents": [FULL, [op("checkpoint", name="full")], CHANGED, [op("checkpoint", name="changed")], [op("restore", name="full")], [move("head", translate=[0, 0, 2])], [op("checkpoint", name="full")], [op("delete_object", object="head")]],
    # Files of 0.6.0 that 0.7.0 went on with: old rules, then new ones.
    "on_from_060_keys": [[move("box", translate=[2, 0, 0], rotate_deg=[0, 90, 0])], [key("turn", "box", 2, euler=[0, 0, 180])]],
    "on_from_060_asset": [[op("asset", kind="chair", name="new", center=[3, 0, 0])], [op("duplicate", object="new", name="new.1", linked=True, translate=[2, 0, 0])]],
    "on_from_060_dissolve": [[op("dissolve", object="g", vertices=[3])], [op("undo", steps=2)], [op("redo")]],
    "on_from_060_import": [[op("import_gltf", data=old.scene_file(), name="again")], [put("again/prop", translate=[0, 5, 0])]],
}
START = {k: "../sessions-0.6.0/%s.mfs" % v for k, v in {
    "on_from_060_keys": "keys_stretch", "on_from_060_asset": "asset_edited", "on_from_060_dissolve": "dissolve_border", "on_from_060_import": "import_tree"}.items()}
# What is left of the past, and how the old model takes new commands.
THEN = {
    "checkpoint_contents": [[op("restore", name="full")], [op("restore", name="changed")], [op("undo", steps=5)]],
    "modifiers_linked": [[op("apply_modifier", object="c", all=True)]],
    "modifiers_parented": [[op("apply_modifier", object="cart", all=True)]],
    "shape_keys": [[op("shape_key_apply", object="face")], [op("shape_key_set", object="face", name="more", mute=False), op("shape_key_remove", object="face", name="smile")]],
    "vertex_groups": [[op("hair_generate", object="arm", name="new", count=20, points=3, vertex_group="fur"), op("vertex_group_remove", object="arm", group="fur")]],
    "actions_deleted": [[op("undo", steps=7)]],
    "checkpoints": [[op("restore", name="second")], [op("undo", steps=4)]],
    "history": [[op("redo", steps=2)], [op("undo", steps=3)]],
    "keys_move_along": [[move("box", translate=[0, 1, 0])]],
    "on_from_060_keys": [[op("undo", steps=3)]],
}

if __name__ == "__main__":
    old.make(sys.argv[1], "0.7.0", HERE, CASES, sys.argv[2:], START, THEN)
