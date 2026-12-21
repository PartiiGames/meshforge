# SPDX-License-Identifier: MIT OR Apache-2.0
#
# meshforge vs Blender: a whole modifier stack evaluated in order (mod-boolean
# track): Mirror, Solidify, Bevel, Array, Subdivision Surface and a Boolean
# difference with a second object that has its own Array modifier. Imported
# by blender_bench.py, which merges OPS and GENERATORS into its own tables.
#
# Clean-room note: our own code; it drives Blender only through its public
# Python API (bpy), with modifier names and properties taken from the
# Blender manual and Python API reference. No Blender source code was read
# or copied.

import math

import bmesh
import bpy
import numpy as np

import __main__ as bb  # blender_bench.py, run as the script


def gen_half_sheet(n, amp=0.2):
    """An n x n grid over x in [0, 1], y in [-0.5, 0.5], z = amp (1 - x^2);
    vertex (i, j) at j (n + 1) + i, quads [v, v+1, v+1+w, v+w] (normal +z).
    Mirrored in crates/meshforge-bench/src/modstack.rs."""
    n = int(n)
    J, I = np.meshgrid(np.arange(n + 1), np.arange(n + 1), indexing="ij")
    x = I.ravel() / n
    y = -0.5 + J.ravel() / n
    z = float(amp) * (1.0 - x * x)
    pos = np.stack([x, y, z], axis=1)
    w = n + 1
    jj, ii = np.meshgrid(np.arange(n), np.arange(n), indexing="ij")
    v = (jj * w + ii).ravel()
    quads = np.stack([v, v + 1, v + 1 + w, v + w], axis=1).ravel()
    return pos, np.full(n * n, 4), quads


GENERATORS = {
    "half_sheet": gen_half_sheet,
}


def _array(obj, p, name):
    m = obj.modifiers.new(name, "ARRAY")
    m.fit_type = "FIXED_COUNT"
    m.count = int(p["count"])
    m.use_relative_offset = False
    m.use_constant_offset = True
    m.constant_offset_displace = tuple(float(x) for x in p["offset"])
    m.use_object_offset = False
    m.use_merge_vertices = False
    m.use_merge_vertices_cap = False
    return m


class ModifierStack:
    """Fresh host and cutter objects with their modifiers (untimed, prepare);
    the evaluated depsgraph (timed, run: bpy.context.evaluated_depsgraph_get()
    evaluates both stacks, the cutter's first); the evaluated host mesh
    through to_mesh() (untimed, dump / finish)."""

    impl = ("modifier stack on the evaluated depsgraph: Mirror (X, merge), Solidify (simple),"
            " Bevel (angle), Array (constant offset), Subdivision Surface (Catmull-Clark,"
            " use_limit_surface=False), Boolean (Exact, difference) with an object that has an"
            " Array modifier")

    def __init__(self, base, case):
        self.base = base
        self.case = case
        self.p = case["op_params"]
        c = self.p["boolean"]["cutter"]
        pos, sizes, corners = bb.gen_cylinder(c["segments"], c["radius"], c["height"],
                                              tuple(c["center"]))
        self.cutter_mesh = bb.build_mesh("cutter", pos, sizes, corners)

    def prepare(self, i):
        p = self.p
        self.cutter = bb.new_object("cutter", self.cutter_mesh.copy())
        _array(self.cutter, p["boolean"]["cutter_array"], "array")
        self.obj = bb.new_object(self.case["name"], self.base.copy())
        o = self.obj
        m = o.modifiers.new("mirror", "MIRROR")
        m.use_axis = (True, False, False)
        m.use_bisect_axis = (False, False, False)
        m.use_mirror_merge = True
        m.merge_threshold = float(p.get("mirror_merge", 1e-4))
        m.use_clip = False
        s = p["solidify"]
        m = o.modifiers.new("solidify", "SOLIDIFY")
        m.solidify_mode = "EXTRUDE"
        m.thickness = float(s["thickness"])
        m.offset = float(s.get("offset", -1.0))
        m.use_even_offset = False
        m.use_rim = True
        m.use_rim_only = False
        m.use_flip_normals = False
        m.use_quality_normals = False
        b = p["bevel"]
        m = o.modifiers.new("bevel", "BEVEL")
        m.affect = "EDGES"
        m.offset_type = "OFFSET"
        m.width = float(b["width"])
        m.segments = int(b["segments"])
        m.profile = 0.5
        m.limit_method = "ANGLE"
        m.angle_limit = math.radians(float(b["angle_deg"]))
        m.use_clamp_overlap = True
        m.harden_normals = False
        _array(o, p["array"], "array")
        m = o.modifiers.new("subsurf", "SUBSURF")
        m.subdivision_type = "CATMULL_CLARK"
        m.levels = int(p["subdivide"]["levels"])
        m.render_levels = int(p["subdivide"]["levels"])
        m.use_limit_surface = False
        m.use_creases = False
        m.use_custom_normals = False
        m = o.modifiers.new("boolean", "BOOLEAN")
        m.operation = p["boolean"].get("mode", "difference").upper()
        m.solver = "EXACT"
        m.object = self.cutter
        if hasattr(m, "use_self"):
            m.use_self = False
        if hasattr(m, "use_hole_tolerant"):
            m.use_hole_tolerant = False

    def run(self):
        dg = bpy.context.evaluated_depsgraph_get()
        self.ev = self.obj.evaluated_get(dg)
        self.nfaces = len(self.ev.data.polygons)

    def _mesh(self):
        dg = bpy.context.evaluated_depsgraph_get()
        return self.obj.evaluated_get(dg).to_mesh()

    def dump(self, path):
        me = self._mesh()
        bb.write_meshfile(path, me)
        self.obj.evaluated_get(bpy.context.evaluated_depsgraph_get()).to_mesh_clear()

    def finish(self):
        ev = self.obj.evaluated_get(bpy.context.evaluated_depsgraph_get())
        me = ev.to_mesh()
        c = bb.mesh_counts(me)
        bm = bmesh.new()
        bm.from_mesh(me)
        nonmanifold = sum(1 for e in bm.edges if not e.is_manifold)
        boundary = sum(1 for e in bm.edges if e.is_boundary)
        vol = bm.calc_volume(signed=True) if nonmanifold == 0 else None
        bm.free()
        ev.to_mesh_clear()
        bb.remove_object(self.obj)
        bb.remove_object(self.cutter)
        return c, {"closed": nonmanifold == 0, "nonmanifold_edges": nonmanifold,
                   "boundary_edges": boundary, "volume": vol}


OPS = {
    "modifier_stack": {"default": ModifierStack},
}
