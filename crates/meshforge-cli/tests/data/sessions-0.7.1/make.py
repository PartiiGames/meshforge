#!/usr/bin/env python3
"""Makes the session files here with the real meshforge 0.7.1.

    python3 make.py path/to/meshforge-0.7.1

As ../sessions-0.6.0/make.py, whose code it uses: seams and sharp edges that
end up on two borders when a part of a mesh is turned, and what is left of
them when it is turned back; edits that took a modifier stack over
`max_faces`; a cloth of many parts in each other; and, in `lined_*`, faces with corners in line that
0.7.1 split into triangles one of which was reversed, by each command that
works on triangles. tests/sessions_070.rs opens each file with the
current program and compares. Only our own generated shapes.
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
}

if __name__ == "__main__":
    old.make(sys.argv[1], "0.7.1", HERE, CASES, sys.argv[2:])
