# SPDX-License-Identifier: MIT OR Apache-2.0
#
# meshforge vs Blender: everyday mesh-editing cases (parity-edit track).
# Imported by blender_bench.py, which merges OPS into its own table.
#
# Clean-room note: our own code; it drives Blender only through its public
# Python API (bpy / bmesh), with operator names and parameters taken from
# the Blender manual. No Blender source code was read or copied.

import math

import bpy
import bmesh

import __main__ as bb  # blender_bench.py, run as the script


def _vec(p, key, default):
    v = p.get(key, default)
    return (float(v[0]), float(v[1]), float(v[2]))


class _EditModeOp:
    """Shared edit-mode plumbing: a fresh object per repeat, edit mode and
    select-all untimed (prepare), the operator timed (run), object mode and
    the result mesh untimed (dump / finish)."""

    def __init__(self, base, case):
        self.base = base
        self.case = case
        self.p = case.get("op_params", {})

    def prepare(self, i):
        self.obj = bb.new_object(self.case["name"], self.base.copy())
        bpy.ops.object.mode_set(mode="EDIT")
        bpy.ops.mesh.select_mode(type="FACE")
        bpy.ops.mesh.select_all(action="SELECT")

    def dump(self, path):
        bpy.ops.object.mode_set(mode="OBJECT")
        bb.write_meshfile(path, self.obj.data)

    def finish(self):
        if self.obj.mode != "OBJECT":
            bpy.ops.object.mode_set(mode="OBJECT")
        c = bb.mesh_counts(self.obj.data)
        bb.remove_object(self.obj)
        return c, {}


class Bisect(_EditModeOp):
    """bisect: plane point + normal, fill / clear_inner / clear_outer,
    threshold (the manual's Bisect tool, run on everything selected)."""

    impl = "bpy.ops.mesh.bisect (edit mode, all selected)"

    def __init__(self, base, case):
        super().__init__(base, case)
        p = self.p
        n = _vec(p, "normal", (0.0, 0.0, 1.0))
        # plane_no is clamped to [-1, 1] per component (measured: (-2.57, 3, 0)
        # cut as (-1, 1, 0)), so pass it normalised.
        ln = math.sqrt(sum(x * x for x in n))
        self.kw = dict(
            plane_co=_vec(p, "point", (0.0, 0.0, 0.0)),
            plane_no=tuple(x / ln for x in n),
            use_fill=bool(p.get("fill", False)),
            clear_inner=bool(p.get("clear_inner", False)),
            clear_outer=bool(p.get("clear_outer", False)),
            threshold=float(p.get("threshold", 0.0001)),
        )

    def run(self):
        r = bpy.ops.mesh.bisect(**self.kw)
        if "FINISHED" not in r:
            raise RuntimeError("mesh.bisect returned %r" % (r,))


class KnifeLine(Bisect):
    """knife_line: a straight knife-project line through the whole object,
    cut through. Blender's Knife Project needs a 3D view (its poll fails
    under blender -b), so the headless equivalent of a straight line that
    runs past the object on both ends is Bisect without fill or clear, on
    the plane spanned by the line and the view direction."""

    impl = "bpy.ops.mesh.bisect (edit mode; plane through the line and the view direction)"

    def __init__(self, base, case):
        p = dict(case.get("op_params", {}))
        a, b = p["points"][0], p["points"][1]
        d = [b[k] - a[k] for k in range(3)]
        w = p.get("direction", [0.0, 0.0, -1.0])
        n = [d[1] * w[2] - d[2] * w[1], d[2] * w[0] - d[0] * w[2], d[0] * w[1] - d[1] * w[0]]
        case = dict(case)
        case["op_params"] = {"point": a, "normal": n, "threshold": p.get("threshold", 1e-7)}
        super().__init__(base, case)


OPS = {
    "bisect": {"default": Bisect},
    "knife_line": {"default": KnifeLine},
}
