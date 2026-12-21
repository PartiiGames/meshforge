# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Blender side of the shading / normals rows (ops shade, shade_auto_smooth,
# mark_sharp, weighted_normals, recalculate_normals, flip_normals,
# transfer_normals, set_normals). Imported by blender_bench.py, whose helpers
# (new_object, write_meshfile, ...) it uses through __main__.
#
# Clean-room note: our own code; it drives Blender only through its public
# Python API (bpy, bmesh). No Blender source was read.
#
# The result mesh is written with Blender's own corner normals
# (Mesh.corner_normals, polygon by polygon), so bench-quality can measure
# the per-corner angle against ours. Timed: the operator plus the first read
# of corner_normals (Blender computes normals lazily; meshforge's timed call
# returns them), except mark_sharp (only the marking, in edit mode, like
# ours) and recalculate_normals / flip_normals (only the winding change).

import math

import bpy
import numpy as np

import __main__ as bb


def _touch_normals(me):
    # Reading one element evaluates the whole corner normal array.
    return me.corner_normals[0].vector


def _flipped_input(base, every):
    """A copy of `base` with every `every`-th polygon (0, every, 2*every,
    ...) wound the other way: its corner list reversed (as meshforge-bench
    does)."""
    nv, nf = len(base.vertices), len(base.polygons)
    co = np.empty(nv * 3, dtype=np.float32)
    base.vertices.foreach_get("co", co)
    sizes = np.empty(nf, dtype=np.int32)
    starts = np.empty(nf, dtype=np.int32)
    base.polygons.foreach_get("loop_total", sizes)
    base.polygons.foreach_get("loop_start", starts)
    lv = np.empty(len(base.loops), dtype=np.int32)
    base.loops.foreach_get("vertex_index", lv)
    corners = []
    for f in range(nf):
        c = list(lv[starts[f]:starts[f] + sizes[f]])
        if every > 0 and f % every == 0:
            c.reverse()
        corners.extend(c)
    return bb.build_mesh("flipped", co.reshape(-1, 3), sizes, corners)


def _tri_sphere(segments, rings, radius):
    """UV sphere with every quad split (a, b, c) + (a, c, d): the transfer
    source (triangles, so 'nearest face interpolated' is unambiguous)."""
    pos, sizes, corners = bb.gen_uv_sphere(segments, rings, radius)
    out, k = [], 0
    for n in sizes:
        c = list(corners[k:k + n])
        k += n
        if n == 4:
            out += [c[0], c[1], c[2], c[0], c[2], c[3]]
        else:
            out += c
    return bb.build_mesh("tri_sphere", pos, np.full(len(out) // 3, 3), out)


class _Base:
    impl = None

    def __init__(self, base, case):
        self.base = base
        self.p = case.get("op_params", {})

    def prepare(self, i):
        self.obj = bb.new_object("normals", self.base.copy())
        self.setup()

    def setup(self):
        pass

    def dump(self, path):
        if self.obj.mode != "OBJECT":
            bpy.ops.object.mode_set(mode="OBJECT")
        bb.write_meshfile(path, self.obj.data, corner_normals=True)

    def finish(self):
        if self.obj.mode != "OBJECT":
            bpy.ops.object.mode_set(mode="OBJECT")
        c = bb.mesh_counts(self.obj.data)
        extra = {"sharp_edges": _sharp_count(self.obj.data)}
        bb.remove_object(self.obj)
        return c, extra


def _sharp_count(me):
    a = me.attributes.get("sharp_edge")
    if a is None:
        return 0
    v = np.zeros(len(me.edges), dtype=bool)
    a.data.foreach_get("value", v)
    return int(v.sum())


class Shade(_Base):
    impl = "bpy.ops.object.shade_smooth / shade_flat + first read of Mesh.corner_normals"

    def run(self):
        if self.p.get("mode", "smooth") == "flat":
            bpy.ops.object.shade_flat()
        else:
            bpy.ops.object.shade_smooth(keep_sharp_edges=True)
        _touch_normals(self.obj.data)


class AutoSmooth(_Base):
    impl = ("bpy.ops.object.shade_smooth_by_angle (keep_sharp_edges) + first read of "
            "Mesh.corner_normals")

    def run(self):
        bpy.ops.object.shade_smooth_by_angle(
            angle=math.radians(float(self.p.get("angle_deg", 30.0))), keep_sharp_edges=True)
        _touch_normals(self.obj.data)


class MarkSharp(_Base):
    impl = ("edit mode: bpy.ops.mesh.edges_select_sharp + bpy.ops.mesh.mark_sharp "
            "(object shaded smooth first, untimed)")

    def setup(self):
        bpy.ops.object.shade_smooth(keep_sharp_edges=True)
        bpy.ops.object.mode_set(mode="EDIT")
        bpy.ops.mesh.select_mode(type="EDGE")
        bpy.ops.mesh.select_all(action="DESELECT")

    def run(self):
        bpy.ops.mesh.edges_select_sharp(sharpness=math.radians(float(self.p.get("angle_deg", 30.0))))
        bpy.ops.mesh.mark_sharp()


class WeightedNormals(_Base):
    impl = ("Weighted Normal modifier + bpy.ops.object.modifier_apply + first read of "
            "Mesh.corner_normals (shaded smooth, sharp edges marked, untimed)")

    MODES = {"face_area": "FACE_AREA", "corner_angle": "CORNER_ANGLE",
             "face_area_angle": "FACE_AREA_WITH_ANGLE"}

    def setup(self):
        bpy.ops.object.shade_smooth(keep_sharp_edges=True)
        a = self.p.get("sharp_angle_deg")
        if a is not None:
            bpy.ops.object.shade_smooth_by_angle(angle=math.radians(float(a)), keep_sharp_edges=True)
        m = self.obj.modifiers.new("wn", "WEIGHTED_NORMAL")
        m.mode = self.MODES[self.p.get("mode", "face_area")]
        m.weight = int(self.p.get("weight", 50))
        m.thresh = float(self.p.get("threshold", 0.01))
        m.keep_sharp = bool(self.p.get("keep_sharp", False))
        m.use_face_influence = False
        self.mod = m

    def run(self):
        bpy.ops.object.modifier_apply(modifier=self.mod.name)
        _touch_normals(self.obj.data)


class Recalculate(_Base):
    impl = "edit mode, all selected: bpy.ops.mesh.normals_make_consistent"

    def prepare(self, i):
        me = _flipped_input(self.base, int(self.p.get("flip_every", 0)))
        self.obj = bb.new_object("recalc", me)
        bpy.ops.object.mode_set(mode="EDIT")
        bpy.ops.mesh.select_mode(type="FACE")
        bpy.ops.mesh.select_all(action="SELECT")

    def run(self):
        bpy.ops.mesh.normals_make_consistent(inside=bool(self.p.get("inside", False)))

    def dump(self, path):
        bpy.ops.object.mode_set(mode="OBJECT")
        bb.write_meshfile(path, self.obj.data)


class Flip(_Base):
    impl = "Mesh.flip_normals (every face)"

    def run(self):
        self.obj.data.flip_normals()

    def dump(self, path):
        bb.write_meshfile(path, self.obj.data)


class Transfer(_Base):
    impl = ("Data Transfer modifier (face corner data: custom normals, nearest face "
            "interpolated) + bpy.ops.object.modifier_apply + first read of Mesh.corner_normals")

    def setup(self):
        s = self.p["source"]
        self.src = bb.new_object("src", _tri_sphere(s["segments"], s["rings"], s["radius"]))
        bpy.ops.object.shade_smooth(keep_sharp_edges=True)
        for o in bpy.context.scene.objects:
            o.select_set(False)
        self.obj.select_set(True)
        bpy.context.view_layer.objects.active = self.obj
        bpy.ops.object.shade_smooth(keep_sharp_edges=True)
        m = self.obj.modifiers.new("dt", "DATA_TRANSFER")
        m.object = self.src
        m.use_loop_data = True
        m.data_types_loops = {"CUSTOM_NORMAL"}
        m.loop_mapping = "POLYINTERP_NEAREST"
        m.use_object_transform = False
        self.mod = m

    def run(self):
        bpy.ops.object.modifier_apply(modifier=self.mod.name)
        _touch_normals(self.obj.data)

    def finish(self):
        r = super().finish()
        bb.remove_object(self.src)
        return r


class SetDirection(_Base):
    impl = "Mesh.normals_split_custom_set (one direction on every corner) + first read of Mesh.corner_normals"

    def setup(self):
        d = np.asarray(self.p.get("direction", [0.0, 0.0, 1.0]), dtype=np.float64)
        d = d / np.linalg.norm(d)
        self.normals = [tuple(d)] * len(self.obj.data.loops)

    def run(self):
        self.obj.data.normals_split_custom_set(self.normals)
        _touch_normals(self.obj.data)


OPS = {
    "shade": {"default": Shade},
    "shade_auto_smooth": {"default": AutoSmooth},
    "mark_sharp": {"default": MarkSharp},
    "weighted_normals": {"default": WeightedNormals},
    "recalculate_normals": {"default": Recalculate},
    "flip_normals": {"default": Flip},
    "transfer_normals": {"default": Transfer},
    "set_normals": {"default": SetDirection},
}
