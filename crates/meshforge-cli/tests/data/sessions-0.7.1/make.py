#!/usr/bin/env python3
"""Makes the session files here with the real meshforge 0.7.1.

    python3 make.py path/to/meshforge-0.7.1

As ../sessions-0.6.0/make.py, whose code it uses: seams and sharp edges that
end up on two borders when a part of a mesh is turned, and what is left of
them when it is turned back; edits that took a modifier stack over
`max_faces`; a cloth of many parts in each other; and, in `lined_*`, faces with corners in line that
0.7.1 split into triangles one of which was reversed, by each command that
works on triangles; in `touching`, the same of faces whose outline touches
itself; and, in `other_*`, commands that no other file here or in the older
corpora has. tests/sessions_070.rs opens each file with the
current program and compares. Only our own generated shapes.
"""
import base64
import importlib.util
import os
import struct
import sys
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("make_060", os.path.join(HERE, "../sessions-0.6.0/make.py"))
old = importlib.util.module_from_spec(spec)
spec.loader.exec_module(old)
op, cube = old.op, old.cube


def marked(name, at, **which):
    """A smooth cube with these edges both a seam and sharp."""
    return [cube(name, center=[at, 0, 0]), op("shade_smooth", object=name), op("mark_seam", object=name, **which), op("mark_sharp", object=name, **which)]


def turn(name):
    return op("flip_normals", object=name, faces=[0, 2])


def back(name):
    return op("recalculate_normals", object=name)


def prism(name, outline, first=0):
    """The prism over `outline`, whose lid starts at that corner."""
    n = len(outline)
    o = outline[first:] + outline[:first]
    lines = ["v %r %r %r" % (*p, z) for z in (0, 1) for p in o]
    faces = [range(n, 2 * n), range(n - 1, -1, -1)] + [(i, (i + 1) % n, (i + 1) % n + n, i + n) for i in range(n)]
    lines += ["f " + " ".join(str(v + 1) for v in f) for f in faces]
    return op("import_obj", name=name, data=base64.b64encode(("\n".join(lines) + "\n").encode()).decode())


# From corners 0 and 4 it goes wrong: the diagonal passes through a corner.
L = [[2.8, 2.5], [1.2, 2.5], [1.2, 1.4], [1.2, 0.3], [2.8, 0.3], [2.8, 1.4], [4.4, 1.4], [4.4, 2.5]]
TWO = [prism("l0", L), prism("l4", L, 4)]
# Its last corner lies on the side between the first two.
QUAD = [[0, 0], [0, 0.2], [-0.0354, 0.1458], [0, 0.0219]]
# A corner halfway along two sides.
BAR = [[-1.6, 1.55], [-1.6, 1.0], [-1.05, 1.0], [-0.5, 1.0], [-0.5, 1.55], [-1.05, 1.55]]
CUT = cube("cut", size=0.4, center=[2.4, 1.1, 1])


def split(*names):
    """What is left has no such face: today's export is the same."""
    return [op("triangulate", object=n) for n in names]


def lids(*names):
    """The same, without the triangles deciding what is left."""
    return [op("delete_faces", object=n, faces=[0, 1]) for n in names]


def less(host, what):
    return op("add_modifier", object=host, modifier={"type": "boolean", "with": what, "mode": "difference"})


BOTH = ("l0", "l4")

# Outlines that touch themselves, as `knife` and `boolean` can leave them. The
# first two are two parts that meet at a corner, the next has corners on other
# sides, the last slits. 0.7.1 went wrong from all first corners but one of the
# first two, and from all of the others.
SIX = [[0, 0], [2, 0], [0, 2], [2, 4], [0, 4], [0, 2]]
SEVEN = [[29999.771, -14999.758], [29999.883, -14999.752], [29999.771, -14999.623], [29999.924, -14999.686],
         [29999.924, -14999.475], [29999.771, -14999.475], [29999.771, -14999.623]]
ON_SIDES = [[1, 0], [2, 0], [2, 2], [1, 1], [0, 2], [0, 1], [2, 1]]
SLITS = [[1, 3], [2, 3], [1, 3], [1, 2], [1, 4], [0, 4], [0, 1], [1, 1], [2, 2], [1, 1], [2, 1], [0, 1],
         [0, 0], [3, 0], [3, 1], [3, 0], [4, 0], [4, 1], [3, 2], [4, 1], [4, 4], [3, 3], [4, 4], [1, 4]]


def touching(start, firsts=(0, 2, 4)):
    """Prisms over them, from some first corners of the first two."""
    return ([prism("%s6_%d" % (start, k), SIX, k) for k in firsts] + [prism("%s7_%d" % (start, k), SEVEN, k) for k in firsts]
            + [prism(start + "sides", ON_SIDES), prism(start + "slits", SLITS)])


def each(prisms, f):
    return [f(c["name"]) for c in prisms]


ALL, CUTS, WRAPS, FEWER = touching("tri", range(6)) + [prism("tri7_6", SEVEN, 6)], touching("cut"), touching("uv"), touching("dec")


def bite(name):
    """A part of the lid of that prism goes."""
    return op("boolean", object=name, mode="difference", **{"with": {"cutsides": "bite2"}.get(name, "bite7" if name.startswith("cut7") else "bite")})


# ---- files of our own for the commands that read one ----------------------

def font():
    """A TrueType font with an `I`, and an `L` whose foot is curved."""
    def table(fmt, *v):
        return struct.pack(">" + fmt, *v)

    def glyph(points):
        xs, ys = [p[0] for p in points], [p[1] for p in points]
        g = table("5hHH", 1, min(xs), min(ys), max(xs), max(ys), len(points) - 1, 0) + bytes(p[2] for p in points)
        for v in (xs, ys):
            g += table("%dh" % len(v), *[b - a for a, b in zip([0] + v, v)])
        return g + bytes(-len(g) % 4)

    glyphs = [b"", glyph([(0, 0, 1), (0, 700, 1), (100, 700, 1), (100, 0, 1)]),
              glyph([(0, 0, 1), (0, 700, 1), (100, 700, 1), (100, 100, 1), (400, 100, 1), (400, 0, 0), (300, 0, 1)])]
    at = [sum(map(len, glyphs[:k])) for k in range(len(glyphs) + 1)]
    tables = {
        b"cmap": table("4HI", 0, 1, 3, 10, 12) + table("2H3I", 12, 0, 40, 0, 2) + table("6I", 73, 73, 1, 76, 76, 2),
        b"glyf": b"".join(glyphs),
        b"head": table("4I2H", 0x10000, 0x10000, 0, 0x5F0F3CF5, 0, 1000) + bytes(16) + table("9h", 0, 0, 600, 700, 0, 8, 2, 1, 0),
        b"hhea": table("I3h", 0x10000, 800, -200, 0) + bytes(24) + table("H", 3),
        b"hmtx": table("6H", 500, 0, 200, 0, 500, 0),
        b"loca": table("4I", *at),
        b"maxp": table("IH", 0x5000, 3),
    }
    head, body = table("I4H", 0x10000, len(tables), 64, 2, 48), b""
    for name, t in tables.items():
        head += name + table("3I", 0, 12 + 16 * len(tables) + len(body), len(t))
        body += t + bytes(-len(t) % 4)
    return base64.b64encode(head + body).decode()


def png():
    """2 x 2 pixels, RGB."""
    def chunk(kind, d):
        return struct.pack(">I", len(d)) + kind + d + struct.pack(">I", zlib.crc32(kind + d))

    rows = b"\0\xff\0\0\0\xff\0" + b"\0\0\0\xff\xff\xff\xff"
    return base64.b64encode(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">2I5B", 2, 2, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")).decode()


def stl():
    """A tetrahedron as ASCII STL."""
    at, tris = old.TET
    s = "solid t\n"
    for k in range(0, len(tris), 3):
        s += "facet normal 0 0 0\nouter loop\n" + "".join("vertex %r %r %r\n" % at[v] for v in tris[k:k + 3]) + "endloop\nendfacet\n"
    return base64.b64encode((s + "endsolid t\n").encode()).decode()


SQUARE = [[-0.1, -0.1], [0.1, -0.1], [0.1, 0.1], [-0.1, 0.1]]
WAY = [[0, 0, 0], [0, 1, 0], [1, 1, 0]]


def tube(name, **k):
    return op("create_primitive", kind="cylinder", name=name, segments=12, **k)


CASES = {
    # `seam` and `sharp` each on their own, `cut` as the turned part leaves it.
    "turned_marks": [[cube("seam"), op("mark_seam", object="seam", edges=[[0, 4]]), *marked("both", 2, edges=[[0, 4]]), *marked("cut", 4, edges=[[0, 4]]), *marked("all", 6, select={"all": True}),
                      cube("sharp", center=[8, 0, 0]), op("shade_smooth", object="sharp"), op("mark_sharp", object="sharp", edges=[[0, 4]])],
                     [turn(n) for n in ("seam", "both", "cut", "all", "sharp")], [back(n) for n in ("seam", "both", "all", "sharp")],
                     [op("uv_unwrap", object="all")]],
    # Edited to more than max_faces under its modifiers, and two subdivides
    # on triangles, which 0.7.1 took for 180 faces of 240: today both are refused.
    "grown_stacks": [[op("set_limits", max_faces=200), op("create_primitive", kind="ico_sphere", name="b", subdivisions=1),
                      op("set_modifiers", object="b", modifiers=[{"type": "subdivide", "levels": 1}] * 2)],
                     [op("set_limits", max_faces=2000), old.ball("a"), op("set_modifiers", object="a", modifiers=[{"type": "array", "count": 8, "offset": [3, 0, 0]}])],
                     [op("subdivide", object="a", levels=1)], [op("extrude", object="a", faces=[3], distance=0.1), op("undo")]],
    # More near pairs than self-collision takes now.
    "cloth_heap": [[cube("a"), op("array", object="a", count=500, offset=[0.0005, 0.0003, 0.0002])],
                   [op("cloth_simulate", object="a", frames=1, substeps=4, self_collision=True)]],
    "lined_triangulate": [[*TWO, *split(*BOTH), prism("e0", L), prism("e4", L, 4), *[op("triangulate", object=n, ngon_method="clip") for n in ("e0", "e4")]]],
    "lined_boolean": [[*TWO, CUT, *[op("boolean", object=n, mode="difference", **{"with": "cut"}) for n in BOTH], *split(*BOTH)]],
    "lined_decimate": [[*TWO, *[op("decimate", object=n, ratio=0.75) for n in BOTH], *split(*BOTH)]],
    "lined_unwrap": [[*TWO, *[op("uv_unwrap", object=n) for n in BOTH], *lids(*BOTH)]],
    "lined_weights": [[*TWO, op("create_skeleton", name="rig", joints=[{"name": "low", "head": [2, 0.3, 0.5]}, {"name": "high", "parent": "low", "head": [2, 1.4, 0.5], "tail": [4.4, 2, 0.5]}]),
                       op("auto_weights", objects=list(BOTH), skeleton="rig"), *lids(*BOTH)]],
    "lined_fur": [[*TWO, *[op("hair_fur", object=n, layers=3, length=0.05, texture={"size": 32}) for n in BOTH], *lids(*BOTH)]],
    "lined_scatter": [[*TWO, cube("die", size=0.1), *[op("scatter", objects=["die"], on=n, name="on_" + n, count=24, seed=11) for n in BOTH], *lids(*BOTH)]],
    "lined_modifier": [[*TWO, CUT, *[c for n in BOTH for c in (less(n, "cut"), op("apply_modifier", object=n, all=True))], *split(*BOTH)]],
    # Live stacks that a later command reads, through another live one too.
    "lined_live": [[*TWO, cube("a", size=2, center=[2.4, 1.1, 1]), less("a", "l0"), cube("b", size=3, center=[2.4, 1.1, 1]), less("b", "a"), op("apply_modifier", object="b", all=True)],
                   [op("delete_object", object="a"), *split("b", *BOTH)]],
    # The one kind of file that shows another model today: such a face, and a
    # modifier that is still on the object and reads one. (expected.json has what
    # 0.7.1 showed; `live_modifiers_and_exports_are_todays` says what is new.)
    "lined_kept": [[TWO[0], cube("a", size=2, center=[2.4, 1.1, 1]), less("a", "l0")]],
    # A live boolean that leaves holes at a corner halfway along a side, though no
    # triangle is reversed: the same today.
    "lined_bar": [[prism("a", BAR), cube("cut", size=0.158, center=[-1.357, 1.55, 1]), less("a", "cut")]],
    "lined_quad": [[prism("q", QUAD), prism("t", QUAD), prism("c", QUAD), cube("bit", size=0.05, center=[-0.01, 0.1, 1]), op("boolean", object="c", mode="difference", **{"with": "bit"}),
                    op("uv_unwrap", object="t"), *split("q", "t", "c")]],
    "touching": [[*ALL, *split(*each(ALL, lambda n: n))],
                 [cube("bite", size=0.4, center=[0.8, 0.5, 1]), cube("bite2", size=0.2, center=[1.6, 0.4, 1]), cube("bite7", size=0.04, center=[29999.8, -14999.7, 1]), *CUTS, *each(CUTS, bite), *split(*each(CUTS, lambda n: n))],
                 [*WRAPS, *each(WRAPS, lambda n: op("uv_unwrap", object=n)), *lids(*each(WRAPS, lambda n: n))],
                 [*FEWER, *each(FEWER, lambda n: op("decimate", object=n, ratio=0.75))]],
    # Commands that make an object.
    "other_shapes": [[op("lathe", name="cup", profile=[[0, 0], [0.4, 0], [0.4, 1], [0.35, 1], [0.35, 0.1], [0, 0.1]], segments=8, sharp=[1, 2, 3, 4]),
                      op("revolve", name="ring", profile=[[0.3, 0], [0.5, 0], [0.5, 0.2], [0.3, 0.2]], closed=True, segments=8),
                      op("sweep", name="rail", profile=SQUARE, path=WAY, smooth=3, scale=[1, 0.5], twist_deg=45), op("pipe", name="pipe", path=WAY, radius=0.1, segments=6, smooth=2),
                      op("tube", name="hoop", path=[[1, 0, 0], [0, 0, 1], [-1, 0, 0], [0, 0, -1]], closed=True, smooth=3, radius=0.1, inner_radius=0.05, segments=6),
                      op("loft", name="blade", sections=[{"points": SQUARE, "y": 0}, {"y": 0.7, "scale": 0.8}, {"y": 1, "scale": 0.3, "rotate_deg": [0, 20, 0]}]),
                      op("helix", name="spring", radius=0.3, pitch=0.2, turns=2, tube_radius=0.04, segments_per_turn=8, tube_segments=5),
                      op("thread", name="bolt", radius=0.1, length=0.3, pitch=0.1, segments=8, rows_per_pitch=6)],
                     [old.ball("egg", radius=0.4), op("convex_hull", object="egg", name="hull", vertices=[0, 5, 9, 17, 23, 31, 40, 52]),
                      op("import_stl", name="tet", data=stl()), op("load_font", name="own", data=font()),
                      op("create_text", name="il", text="IL", font="own", size=0.5, depth=0.1), op("create_text", name="ok", text="OK", size=0.5, depth=0.1, bevel=0.01, bevel_segments=1)],
                     [cube("slice", size=0.3, center=[1, 0, 0]), op("spin", object="slice", faces=[0], angle_deg=90, steps=4),
                      op("create_primitive", kind="circle", name="coil", radius=0.1, segments=6), op("screw", object="coil", offset=0.3, axis=[0, 0, 1], center=[-0.5, 0, 0], turns=1.5, steps=8)],
                     [op("garment", kind="dress_form"), op("garment", kind="tshirt", form="dress_form", target_vertices=500, chest=1.1), op("garment", kind="cap", target_vertices=500)]],
    # Commands that change one: its shape, shading and tags; its UVs and maps; weights, shape keys and fit.
    "other_edits": [[cube("block"), op("bevel", object="block", select={"sharper_than_deg": 30}, width=0.1, segments=2), op("weighted_normals", object="block", mode="face_area", weight=50),
                     op("tag", object="block", name="here", faces=[0, 1, 2]), op("tag", object="block", name="there", faces=[3, 4]), op("untag", object="block", name="here", faces=[1]),
                     cube("bar"), op("loop_cut", object="bar", select={"edges": "vertical"}, cuts=2), op("shade_smooth", object="bar"), op("mark_sharp", object="bar", angle_deg=30), op("clear_sharp", object="bar", edges=[[0, 4]]),
                     op("set_normals", object="bar", direction=[0, 1, 0], faces=[0]), op("set_modifiers", object="bar", modifiers=[{"type": "subdivide", "levels": 1}, {"type": "array", "count": 2, "offset": [2, 0, 0]}]),
                     op("remove_modifier", object="bar", index=0),
                     cube("half", center=[0.6, 0, 0]), op("mirror", object="half", axis="x"), old.ball("near"), op("merge_by_distance", object="near", distance=0.15),
                     old.ball("soft"), op("smooth", object="soft", factor=0.5, repeat=3), op("shade_smooth", object="soft"), op("shade_flat", object="soft", faces=[0, 1]),
                     old.ball("even", center=[0.1, 0, 0]), op("symmetrize", object="even", axis="x", keep="positive"), op("shade_auto_smooth", object="even", angle_deg=30),
                     tube("pot", capped=False), op("grid_fill", object="pot", loop_vertex=0, span=2)],
                    [old.ball("peach"), op("uv_unwrap", object="peach"), op("uv_pin", object="peach", vertices=[0, 1, 2, 3]), op("uv_relax", object="peach", iterations=5),
                     cube("box"), op("uv_stitch", object="box", select={"edges": "border", "of": {"tag": "top"}}),
                     op("uv_unwrap", object="soft"), op("uv_align", object="soft", mode="rotate"), op("uv_unwrap", object="even"), op("uv_align", object="even", mode="straighten", axis="u", selected_only=False),
                     cube("plank", size=0.5), op("uv_unwrap", object="plank"), op("uv_texel", objects=["box", "plank"], mode="equalize"), op("uv_udim", object="plank", tiles=2),
                     cube("plate"), op("uv_unwrap", object="plate"), old.ball("stud", radius=0.6), op("bake_normal", object="plate", source=["stud"], size=16, extrusion=0.2),
                     op("bake_curvature", object="peach", size=16), op("bake_thickness", object="peach", size=16, samples=4, distance=0.5), op("load_image", name="dots", data=png()),
                     op("set_material", object="plate", name="plate", base_color_texture={"image": "dots"}, normal_texture={"image": "plate_normal"}),
                     op("set_material", object="peach", name="peach", base_color_texture={"image": "peach_curvature"}, emissive=[1, 1, 1], emissive_texture={"image": "peach_thickness"})],
                    [cube("arm"), op("subdivide", object="arm", levels=2), old.RIG, op("auto_weights", objects=["arm"], skeleton="rig"), op("vertex_group_add", object="arm", group="mask"),
                     op("vertex_group_add", object="arm", group="cuff"), op("vertex_group_remove", object="arm", group="mask"),
                     op("duplicate", object="arm", name="glove", translate=[3, 0, 0]), op("vertex_group_remove", object="glove", group="high"),
                     old.ball("sleeve", radius=0.8), op("transfer_weights", object="sleeve", **{"from": "arm"}), op("weights_clean", object="sleeve", threshold=0.3), op("weights_limit", object="arm", limit=1),
                     old.ball("face"), *[c for n, size, v in (("wide", [1.2, 0.9, 1], 0.5), ("tall", [1, 1.5, 1], 0.25), ("deep", [1, 1, 0.6], 1), ("flat", [1, 0.3, 1], 0.75))
                       for c in (op("duplicate", object="face", name=n + "_face", scale=size), op("shape_key_add", object="face", name=n, from_object=n + "_face", value=v), op("delete_object", object=n + "_face"))],
                     op("shape_key_apply", object="face", name="wide"), op("shape_key_remove", object="face", name="tall"),
                     op("create_primitive", kind="capsule", name="doll", radius=0.15, height=0.8, segments=12, rings=3), tube("coat", radius=0.12, height=0.3, capped=False),
                     op("loop_cut", object="coat", select={"edges": "vertical"}, cuts=3), op("shrinkwrap", object="coat", target="doll", offset=0.01, smooth=2)]],
}

if __name__ == "__main__":
    old.make(sys.argv[1], "0.7.1", HERE, CASES, sys.argv[2:])
