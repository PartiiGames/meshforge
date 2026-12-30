# SPDX-License-Identifier: MIT OR Apache-2.0
#
# meshforge vs Blender: voxel remesh, live decimate and skin. Imported by
# blender_bench.py, which merges OPS into its own table.
#
# Clean-room note: our own code; it drives Blender only through its public
# Python API (bpy), with modifier, operator and property names taken from
# the Blender manual and Python API reference. No Blender source code was
# read or copied.

import math

import bpy

import __main__ as bb  # blender_bench.py, run as the script
from modwrap_bench import _Stage


class Remesh(_Stage):
    impl = "Remesh modifier, mode VOXEL (voxel_size, adaptivity) on the evaluated depsgraph"

    def add(self, mods):
        m = mods.new("remesh", "REMESH")
        m.mode = "VOXEL"
        m.voxel_size = float(self.p["voxel_size"])
        m.adaptivity = float(self.p.get("adaptivity", 0.0))


class RemeshProject:
    """The sculpting operator: the only voxel remesh in Blender that
    projects onto the source (Preserve Volume)."""

    impl = "bpy.ops.object.voxel_remesh with Preserve Volume (Mesh.use_remesh_preserve_volume), fix poles off, attributes off"

    def __init__(self, base, case):
        self.base = base
        self.case = case

    def prepare(self, i):
        self.obj = bb.new_object(self.case["name"], self.base.copy())
        me = self.obj.data
        p = self.case["op_params"]
        me.remesh_voxel_size = float(p["voxel_size"])
        me.remesh_voxel_adaptivity = float(p.get("adaptivity", 0.0))
        me.use_remesh_preserve_volume = True
        me.use_remesh_fix_poles = False
        me.use_remesh_preserve_attributes = False
        bpy.context.view_layer.objects.active = self.obj
        self.obj.select_set(True)

    def run(self):
        bpy.ops.object.voxel_remesh()

    def dump(self, path):
        bb.write_meshfile(path, self.obj.data)

    def finish(self):
        c = bb.mesh_counts(self.obj.data)
        bb.remove_object(self.obj)
        return c, {}


def voxel_remesh(base, case):
    return (RemeshProject if case["op_params"].get("project") else Remesh)(base, case)


voxel_remesh.impl = "Remesh modifier (VOXEL), or object.voxel_remesh with Preserve Volume when project is set"


class DecimateStage(_Stage):
    impl = "Decimate modifier (Collapse, triangulated) on the evaluated depsgraph"

    def add(self, mods):
        m = mods.new("decimate", "DECIMATE")
        m.decimate_type = "COLLAPSE"
        m.ratio = float(self.p["ratio"])
        m.use_collapse_triangulate = True


def creature(spine, radius):
    """The skeleton of meshforge-bench's remesh.rs: points, edges, radii."""
    points, edges, radii = [], [], []
    for i in range(spine):
        points.append((0.3 * i, 1.5 * math.sin(0.15 * i), 0.0))
        radii.append(radius)
        if i > 0:
            edges.append((i - 1, i))
    for i in range(2, spine - 1, 4):
        c = points[i]
        for side in (-1.0, 1.0):
            at = i
            for k in (1, 2, 3):
                points.append((c[0], c[1] - 0.12 * k * k, side * 0.4 * k))
                radii.append(radius * (1.0 - 0.2 * k))
                edges.append((at, len(points) - 1))
                at = len(points) - 1
    return points, edges, radii


class Skin(_Stage):
    impl = "Skin modifier (radii per vertex, branch smoothing 0, smooth shading off) on the evaluated depsgraph"

    def __init__(self, base, case):
        points, edges, radii = creature(int(case["op_params"]["spine"]), float(case["op_params"]["radius"]))
        me = bpy.data.meshes.new("skeleton")
        me.from_pydata(points, edges, [])
        super().__init__(me, case)
        self.radii = radii

    def add(self, mods):
        m = mods.new("skin", "SKIN")
        m.branch_smoothing = 0.0
        for v, r in zip(self.obj.data.skin_vertices[0].data, self.radii):
            v.radius = (r, r)
        self.obj.data.skin_vertices[0].data[0].use_root = True


OPS = {
    "voxel_remesh": {"default": voxel_remesh},
    "decimate_modifier": {"default": DecimateStage},
    "skin": {"default": Skin},
}
