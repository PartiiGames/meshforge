# SPDX-License-Identifier: MIT OR Apache-2.0
#
# meshforge vs Blender: the Shrinkwrap and Wireframe modifiers as live
# modifier-stack stages (mod-wrap track). Imported by blender_bench.py,
# which merges OPS into its own table.
#
# Clean-room note: our own code; it drives Blender only through its public
# Python API (bpy, mathutils), with modifier names and properties taken
# from the Blender manual and Python API reference. No Blender source code
# was read or copied.

import bmesh
import bpy
from mathutils.bvhtree import BVHTree

import __main__ as bb  # blender_bench.py, run as the script


def _target_mesh(spec):
    pos, sizes, corners = bb.GENERATORS[spec["generator"]](**spec.get("params", {}))
    return bb.build_mesh("target", pos, sizes, corners)


class _Stage:
    """Fresh host (and target) objects with one modifier (untimed,
    prepare); the evaluated depsgraph (timed, run); the evaluated host mesh
    through to_mesh() (untimed, dump / finish)."""

    def __init__(self, base, case):
        self.base = base
        self.case = case
        self.p = case["op_params"]
        self.target_mesh = None
        self.target = None

    def prepare(self, i):
        if self.target_mesh is not None:
            self.target = bb.new_object("target", self.target_mesh.copy())
        self.obj = bb.new_object(self.case["name"], self.base.copy())
        self.add(self.obj.modifiers)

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

    def extra(self, me):
        return {}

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
        x = self.extra(me)
        ev.to_mesh_clear()
        bb.remove_object(self.obj)
        if self.target is not None:
            bb.remove_object(self.target)
        x.update({"closed": nonmanifold == 0, "nonmanifold_edges": nonmanifold,
                  "boundary_edges": boundary, "volume": vol})
        return c, x


class Shrinkwrap(_Stage):
    impl = ("Shrinkwrap modifier on the evaluated depsgraph (target: a second object, no modifiers;"
            " wrap_method / wrap_mode / offset / projection axis, directions and cull from op_params)")

    def __init__(self, base, case):
        super().__init__(base, case)
        self.target_mesh = _target_mesh(self.p["target"])

    def add(self, mods):
        p = self.p
        m = mods.new("shrinkwrap", "SHRINKWRAP")
        m.target = self.target
        m.wrap_method = {"nearest": "NEAREST_SURFACEPOINT", "project": "PROJECT",
                         "nearest_vertex": "NEAREST_VERTEX"}[p.get("mode", "nearest")]
        if m.wrap_method != "NEAREST_VERTEX":
            m.wrap_mode = p.get("snap", "on_surface").upper()
        m.offset = float(p.get("offset", 0.0))
        if m.wrap_method == "PROJECT":
            ax = p.get("axis")
            m.use_project_x = ax == "x"
            m.use_project_y = ax == "y"
            m.use_project_z = ax == "z"
            m.use_positive_direction = bool(p.get("positive", True))
            m.use_negative_direction = bool(p.get("negative", False))
            m.cull_face = p.get("cull", "off").upper()
            m.project_limit = float(p.get("limit", 0.0))
            m.subsurf_levels = 0

    def extra(self, me):
        # Distance of every moved vertex to the target surface, minus offset.
        tgt = BVHTree.FromObject(self.target, bpy.context.evaluated_depsgraph_get())
        off = float(self.p.get("offset", 0.0))
        src = self.base.vertices
        worst, total, moved = 0.0, 0.0, 0
        for v, s in zip(me.vertices, src):
            if (v.co - s.co).length == 0.0:
                continue
            hit = tgt.find_nearest(v.co)
            if hit[0] is None:
                continue
            d = abs(hit[3] - abs(off))
            worst = max(worst, d)
            total += d
            moved += 1
        return {"moved": moved, "offset_error_max": worst,
                "offset_error_mean": total / moved if moved else None}


class Wireframe(_Stage):
    impl = "Wireframe modifier on the evaluated depsgraph (thickness, offset, boundary, even/relative from op_params)"

    def add(self, mods):
        p = self.p
        m = mods.new("wireframe", "WIREFRAME")
        m.thickness = float(p.get("thickness", 0.02))
        m.offset = float(p.get("offset", 0.0))
        m.use_even_offset = bool(p.get("even_thickness", True))
        m.use_relative_offset = bool(p.get("relative_thickness", False))
        m.use_replace = bool(p.get("replace_original", True))
        m.use_boundary = bool(p.get("boundary", False))
        m.use_crease = False
        m.material_offset = 0


OPS = {
    "shrinkwrap_modifier": {"default": Shrinkwrap},
    "wireframe_modifier": {"default": Wireframe},
}
