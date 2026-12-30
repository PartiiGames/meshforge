#!/usr/bin/env python3
"""Makes the session files here with the real meshforge 0.7.1.

    python3 make.py path/to/meshforge-0.7.1

As ../sessions-0.6.0/make.py, whose code it uses: seams and sharp edges that
end up on two borders when a part of a mesh is turned, and what is left of
them when it is turned back; a cloth of many parts in each other. tests/sessions_070.rs opens each file with the
current program and compares. Only our own generated shapes.
"""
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


CASES = {
    # `seam` and `sharp` each on their own, `cut` as the turned part leaves it.
    "turned_marks": [[cube("seam"), op("mark_seam", object="seam", edges=[[0, 4]]), *marked("both", 2, edges=[[0, 4]]), *marked("cut", 4, edges=[[0, 4]]), *marked("all", 6, select={"all": True}),
                      cube("sharp", center=[8, 0, 0]), op("shade_smooth", object="sharp"), op("mark_sharp", object="sharp", edges=[[0, 4]])],
                     [turn(n) for n in ("seam", "both", "cut", "all", "sharp")], [back(n) for n in ("seam", "both", "all", "sharp")],
                     [op("uv_unwrap", object="all")]],
    # More near pairs than self-collision takes now.
    "cloth_heap": [[cube("a"), op("array", object="a", count=500, offset=[0.0005, 0.0003, 0.0002])],
                   [op("cloth_simulate", object="a", frames=1, substeps=4, self_collision=True)]],
}

if __name__ == "__main__":
    old.make(sys.argv[1], "0.7.1", HERE, CASES, sys.argv[2:])
