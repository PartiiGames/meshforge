# SPDX-License-Identifier: MIT OR Apache-2.0
#
# meshforge vs Blender: wave-2 edit cases (edit-b track): smooth, separate,
# triangulate, tris to quads, symmetrize, convex hull, spin, and the ico
# sphere and circle primitives. Imported by blender_bench.py, which merges
# OPS and GENERATORS into its own tables.
#
# Clean-room note: our own code; it drives Blender only through its public
# Python API (bpy), with operator names and parameters taken from the
# Blender manual and Python API reference. No Blender source code was read
# or copied.

import math

import bpy
import numpy as np

import __main__ as bb  # blender_bench.py, run as the script


# --------------------------------------------------------------------------
# Generators (mirrored in crates/meshforge-bench/src/edit_b.rs)
# --------------------------------------------------------------------------

def gen_uv_sphere_noisy(segments, rings, radius=1.0, noise=0.02, seed=0):
    """uv_sphere with vertex i (its f32 position) scaled by
    1 + noise * (2u - 1), u = ((i * 2654435761 + seed * 97) mod 2^32) / 2^32."""
    pos, sizes, corners = bb.gen_uv_sphere(segments, rings, radius)
    i = np.arange(len(pos), dtype=np.uint64)
    h = (i * np.uint64(2654435761) + np.uint64(int(seed) * 97)) % np.uint64(1 << 32)
    d = 1.0 + float(noise) * (2.0 * h.astype(np.float64) / 4294967296.0 - 1.0)
    p32 = pos.astype(np.float32).astype(np.float64)
    return (p32 * d[:, None]).astype(np.float32).astype(np.float64), sizes, corners


def gen_cube_lattice(n, size=0.5, pitch=1.0):
    """n^3 separate axis-aligned cubes of edge `size`, cube (i, j, k) centred
    at pitch * (i, j, k) (i fastest); per cube 8 vertices (x fastest, then
    y, then z) and 6 outward quads."""
    n = int(n)
    h = size / 2.0
    corner = np.array([[x, y, z] for z in (-h, h) for y in (-h, h) for x in (-h, h)])
    quads = np.array([[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4],
                      [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]])
    g = np.arange(n) * pitch
    K, J, I = np.meshgrid(g, g, g, indexing="ij")
    centres = np.stack([I.ravel(), J.ravel(), K.ravel()], axis=1)
    pos = (centres[:, None, :] + corner[None, :, :]).reshape(-1, 3)
    c = (np.arange(len(centres))[:, None, None] * 8 + quads[None, :, :]).ravel()
    return pos, np.full(6 * len(centres), 4), c


def gen_profile_grid(n, size=1.0, offset=1.0):
    """An n x n grid in the XZ plane (y = 0): x from offset to offset + size,
    z from -size/2 to size/2; vertex (i, j) at index j * (n + 1) + i, quads
    [v, v+1, v+1+w, v+w] (normal -Y)."""
    n = int(n)
    t = np.arange(n + 1) / n
    J, I = np.meshgrid(t, t, indexing="ij")
    pos = np.stack([offset + size * I.ravel(), np.zeros(I.size), -size / 2.0 + size * J.ravel()], axis=1)
    w = n + 1
    jj, ii = np.meshgrid(np.arange(n), np.arange(n), indexing="ij")
    v = (jj * w + ii).ravel()
    quads = np.stack([v, v + 1, v + 1 + w, v + w], axis=1).ravel()
    return pos, np.full(n * n, 4), quads


def gen_grid_tris(n, size=2.0):
    """The bench `grid` (XY plane, centred) with every quad split along its
    v -> v+1+w diagonal into [v, v+1, v+1+w] and [v, v+1+w, v+w]."""
    pos, sizes, corners = bb.gen_grid(n, size, (0.0, 0.0, 0.0))
    q = np.asarray(corners).reshape(-1, 4)
    t = np.stack([q[:, [0, 1, 2]], q[:, [0, 2, 3]]], axis=1).reshape(-1)
    return pos, np.full(2 * len(q), 3), t


GENERATORS = {
    "uv_sphere_noisy": gen_uv_sphere_noisy,
    "cube_lattice": gen_cube_lattice,
    "profile_grid": gen_profile_grid,
    "grid_tris": gen_grid_tris,
}


# --------------------------------------------------------------------------
# Ops
# --------------------------------------------------------------------------

class _EditModeOp:
    """A fresh object per repeat, edit mode with every face selected
    (untimed, prepare); the operator (timed, run); object mode and the
    result mesh (untimed, dump / finish)."""

    impl = None

    def __init__(self, base, case):
        self.base = base
        self.case = case
        self.p = case.get("op_params", {})

    def prepare(self, i):
        self.obj = bb.new_object(self.case["name"], self.base.copy())
        bpy.ops.object.mode_set(mode="EDIT")
        bpy.ops.mesh.select_mode(type="FACE")
        bpy.ops.mesh.select_all(action="SELECT")

    def run(self):
        r = self.call()
        if "FINISHED" not in r:
            raise RuntimeError("%s returned %r" % (self.impl, r))

    def dump(self, path):
        if self.obj.mode != "OBJECT":
            bpy.ops.object.mode_set(mode="OBJECT")
        bb.write_meshfile(path, self.obj.data)

    def finish(self):
        if self.obj.mode != "OBJECT":
            bpy.ops.object.mode_set(mode="OBJECT")
        c = bb.mesh_counts(self.obj.data)
        bb.remove_object(self.obj)
        return c, {}


class Smooth(_EditModeOp):
    impl = "bpy.ops.mesh.vertices_smooth (edit mode, all selected)"

    def call(self):
        return bpy.ops.mesh.vertices_smooth(factor=float(self.p.get("factor", 0.5)),
                                            repeat=int(self.p.get("repeat", 1)))


class Triangulate(_EditModeOp):
    impl = "bpy.ops.mesh.quads_convert_to_tris (edit mode, all selected)"

    def call(self):
        return bpy.ops.mesh.quads_convert_to_tris(
            quad_method=self.p.get("quad_method", "beauty").upper(),
            ngon_method=self.p.get("ngon_method", "beauty").upper())


class TrisToQuads(_EditModeOp):
    impl = "bpy.ops.mesh.tris_convert_to_quads (edit mode, all selected; no delimits)"

    def call(self):
        return bpy.ops.mesh.tris_convert_to_quads(
            face_threshold=math.radians(float(self.p.get("face_threshold_deg", 40.0))),
            shape_threshold=math.radians(float(self.p.get("shape_threshold_deg", 40.0))),
            uvs=False, vcols=False, seam=False, sharp=False, materials=False)


class Symmetrize(_EditModeOp):
    impl = "bpy.ops.mesh.symmetrize (edit mode, all selected)"

    def call(self):
        d = ("POSITIVE_" if self.p.get("keep") == "positive" else "NEGATIVE_") + self.p.get("axis", "x").upper()
        return bpy.ops.mesh.symmetrize(direction=d, threshold=float(self.p.get("merge_distance", 1e-4)))


class ConvexHull(_EditModeOp):
    impl = "bpy.ops.mesh.convex_hull (edit mode, all selected, delete_unused, join_triangles off)"

    def call(self):
        return bpy.ops.mesh.convex_hull(delete_unused=True, use_existing_faces=False,
                                        make_holes=False, join_triangles=False)


class Spin(_EditModeOp):
    impl = "bpy.ops.mesh.spin (edit mode, all selected, auto merge)"

    def call(self):
        # meshforge turns right-handed about the axis; Blender's mesh.spin
        # turns the other way for the same signed angle, so the same sweep
        # is -angle here.
        return bpy.ops.mesh.spin(steps=int(self.p["steps"]), dupli=False,
                                 angle=-math.radians(float(self.p.get("angle_deg", 360.0))),
                                 use_auto_merge=True, use_normal_flip=False,
                                 center=tuple(self.p.get("center", (0.0, 0.0, 0.0))),
                                 axis=tuple(self.p.get("axis", (0.0, 0.0, 1.0))))


class SeparateLoose(_EditModeOp):
    """Separate by loose parts (timed); the parts are joined back into one
    object untimed for the counts and the quality file."""

    impl = "bpy.ops.mesh.separate(type='LOOSE') (edit mode, all selected)"

    def call(self):
        return bpy.ops.mesh.separate(type="LOOSE")

    def _rejoin(self):
        if self.obj.mode != "OBJECT":
            bpy.ops.object.mode_set(mode="OBJECT")
        parts = [o for o in bpy.context.scene.objects if o.select_get()]
        if len(parts) > 1:
            self.nparts = len(parts)
            bpy.context.view_layer.objects.active = self.obj
            bpy.ops.object.join()

    def dump(self, path):
        self._rejoin()
        bb.write_meshfile(path, self.obj.data)

    def finish(self):
        self._rejoin()
        c = bb.mesh_counts(self.obj.data)
        bb.remove_object(self.obj)
        return c, {"objects": getattr(self, "nparts", None)}


class _PrimitiveOp:
    """A primitive operator in object mode (timed); the new object is the
    result."""

    impl = None

    def __init__(self, base, case):
        self.case = case
        self.p = case.get("op_params", {})

    def prepare(self, i):
        if bpy.context.object is not None and bpy.context.object.mode != "OBJECT":
            bpy.ops.object.mode_set(mode="OBJECT")

    def run(self):
        r = self.call()
        if "FINISHED" not in r:
            raise RuntimeError("%s returned %r" % (self.impl, r))
        self.obj = bpy.context.active_object

    def dump(self, path):
        bb.write_meshfile(path, self.obj.data)

    def finish(self):
        c = bb.mesh_counts(self.obj.data)
        bb.remove_object(self.obj)
        return c, {}


class IcoSphere(_PrimitiveOp):
    impl = "bpy.ops.mesh.primitive_ico_sphere_add (object mode)"

    def call(self):
        return bpy.ops.mesh.primitive_ico_sphere_add(
            subdivisions=int(self.p["subdivisions"]), radius=float(self.p.get("radius", 1.0)),
            calc_uvs=bool(self.p.get("uvs", True)), enter_editmode=False)


class Circle(_PrimitiveOp):
    impl = "bpy.ops.mesh.primitive_circle_add (object mode)"

    def call(self):
        fill = {"ngon": "NGON", "triangle_fan": "TRIFAN"}[self.p.get("fill", "ngon")]
        return bpy.ops.mesh.primitive_circle_add(
            vertices=int(self.p["segments"]), radius=float(self.p.get("radius", 1.0)),
            fill_type=fill, calc_uvs=bool(self.p.get("uvs", True)), enter_editmode=False)


OPS = {
    "smooth": {"default": Smooth},
    "separate_loose": {"default": SeparateLoose},
    "triangulate": {"default": Triangulate},
    "tris_to_quads": {"default": TrisToQuads},
    "symmetrize": {"default": Symmetrize},
    "convex_hull": {"default": ConvexHull},
    "spin": {"default": Spin},
    "ico_sphere": {"default": IcoSphere},
    "circle": {"default": Circle},
}
