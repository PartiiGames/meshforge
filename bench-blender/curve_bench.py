# SPDX-License-Identifier: MIT OR Apache-2.0
#
# meshforge vs Blender: curves (curve to mesh, the Curve modifier, text on a
# curve). Imported by blender_bench.py, which merges OPS into its table; also
# used by curve_fixtures.py. A case carries meshforge's own command JSON
# (curve_create's splines / flat / twist, curve_to_mesh's options, the
# curve_deform modifier); make_curve() and apply_shape() map it onto Blender.
#
# Clean-room note: our own code; it drives Blender only through its public
# Python API (bpy), with names taken from the Blender manual and Python API
# reference. No Blender source code was read or copied.

import math

import bmesh
import bpy
import numpy as np

import __main__ as bb  # blender_bench.py, run as the script

TWIST = {"minimum": "MINIMUM", "z_up": "Z_UP"}  # y_up has no equivalent


def _handles(v, n):
    return [v] * n if isinstance(v, str) else list(v)


def make_curve(name, spec):
    """A curve object for curve_create's `splines`, `flat`, `twist` and
    `resolution`, linked to the scene."""
    cu = bpy.data.curves.new(name, "CURVE")
    cu.dimensions = "2D" if spec.get("flat") else "3D"
    cu.twist_mode = TWIST[spec.get("twist", "minimum")]
    cu.fill_mode = "NONE" if cu.dimensions == "2D" else "FULL"
    for s in spec["splines"]:
        kind = s.get("type", "bezier").upper()
        pts = s["points"]
        n = len(pts)
        sp = cu.splines.new(kind)
        sp.use_cyclic_u = bool(s.get("cyclic", False))
        sp.resolution_u = int(s.get("resolution", spec.get("resolution", 12)))
        tilt = [math.radians(float(x)) for x in s.get("tilt_deg", [0.0] * n)]
        radius = [float(x) for x in s.get("radius", [1.0] * n)]
        if kind == "BEZIER":
            sp.bezier_points.add(n - 1)
            given = "left" in s or "right" in s
            hl = _handles(s.get("handles", "free" if given else "auto"), n)
            hr = _handles(s.get("handles_right", hl), n)
            for i, p in enumerate(sp.bezier_points):
                p.co = pts[i]
                p.handle_left_type, p.handle_right_type = hl[i].upper(), hr[i].upper()
                p.tilt, p.radius = tilt[i], radius[i]
                l = s["left"][i] if "left" in s else None
                r = s["right"][i] if "right" in s else None
                if given:
                    c = np.array(pts[i], dtype=float)
                    l = tuple(2 * c - np.array(r)) if l is None else l
                    r = tuple(2 * c - np.array(l)) if r is None else r
                    p.handle_left, p.handle_right = l, r
        else:
            sp.points.add(n - 1)
            w = [float(x) for x in s.get("weights", [1.0] * n)]
            for i, p in enumerate(sp.points):
                p.co = (*pts[i], w[i])
                p.tilt, p.radius = tilt[i], radius[i]
            if kind == "NURBS":
                sp.order_u = int(s.get("order", 4))
                sp.use_endpoint_u = bool(s.get("endpoint", not sp.use_cyclic_u))
    ob = bpy.data.objects.new(name, cu)
    bpy.context.scene.collection.objects.link(ob)
    return ob


def apply_shape(ob, o, taper=None):
    """curve_to_mesh's options `o` on curve object `ob`; returns the helper
    objects it made."""
    cu = ob.data
    helpers = []
    cu.bevel_depth = float(o.get("bevel_depth", 0.0))
    cu.bevel_resolution = int(o.get("bevel_resolution", 4))
    cu.extrude = float(o.get("extrude", 0.0))
    cu.offset = float(o.get("offset", 0.0))
    cu.use_fill_caps = bool(o.get("caps", True))
    if cu.dimensions == "2D":
        cu.fill_mode = o.get("fill", "both").upper()
    if "profile" in o:
        pr = make_curve("profile", {"splines": [
            {"type": "poly", "cyclic": True, "points": [[x, y, 0.0] for x, y in o["profile"]]}]})
        cu.bevel_mode = "OBJECT"
        cu.bevel_object = pr
        helpers.append(pr)
    if taper is not None:
        tp = make_curve("taper", taper)
        cu.taper_object = tp
        cu.taper_radius_mode = o.get("taper_mode", "override").upper()
        helpers.append(tp)
    return helpers


def remove(ob):
    cu = ob.data
    bpy.data.objects.remove(ob)
    if isinstance(cu, bpy.types.Curve):
        bpy.data.curves.remove(cu)


def apply_curve_modifier(obj, w, spec):
    """The Curve modifier for curve_deform JSON `w`, following a new curve."""
    cu = make_curve("path", spec)
    cu.data.use_stretch = bool(w.get("stretch", False))
    cu.data.use_deform_bounds = bool(w.get("bounds", False))
    cu.data.use_radius = bool(w.get("radius", True))
    m = obj.modifiers.new("curve", "CURVE")
    m.object = cu
    a = w.get("axis", "x")
    m.deform_axis = ("NEG_" if a[0] == "-" else "POS_") + a[-1].upper()
    return cu


def welded(me):
    """A copy of `me` after Merge by Distance (1e-6), untimed: Blender's caps
    and fills are separate pieces; welded, the result has the structure of
    meshforge's closed solid."""
    bm = bmesh.new()
    bm.from_mesh(me)
    bmesh.ops.remove_doubles(bm, verts=bm.verts, dist=1e-6)
    out = bpy.data.meshes.new("welded")
    bm.to_mesh(out)
    bm.free()
    return out


class CurveToMesh:
    """A fresh curve object with its bevel / extrude / fill settings
    (untimed); evaluation + new_from_object (timed)."""

    impl = ("curve object (bevel, extrude, fill) evaluated + bpy.data.meshes.new_from_object;"
            " counts after an untimed Merge by Distance")

    def __init__(self, base, case):
        self.p = case["op_params"]

    def prepare(self, i):
        self.obj = make_curve("curve", self.p["curve"])
        self.helpers = apply_shape(self.obj, self.p["mesh"], self.p.get("taper"))
        self.out = self.weld = None

    def run(self):
        dg = bpy.context.evaluated_depsgraph_get()
        dg.update()
        self.out = bpy.data.meshes.new_from_object(self.obj.evaluated_get(dg))

    def _weld(self):
        if self.weld is None:
            self.weld = welded(self.out)
        return self.weld

    def dump(self, path):
        bb.write_meshfile(path, self._weld())

    def finish(self):
        me = self._weld()
        c = bb.mesh_counts(me)
        extra = {"raw_counts": bb.mesh_counts(self.out),
                 "counts_are": "after an untimed Merge by Distance (1e-6)"}
        for o in [self.obj] + self.helpers:
            remove(o)
        bpy.data.meshes.remove(self.out)
        bpy.data.meshes.remove(me)
        return c, extra


class CurveDeform:
    """A fresh object with one Curve modifier and its curve object (untimed);
    the evaluated depsgraph (timed)."""

    impl = "Curve modifier on the evaluated depsgraph"

    def __init__(self, base, case):
        self.base = base
        self.case = case
        self.p = case["op_params"]

    def prepare(self, i):
        self.obj = bb.new_object(self.case["name"], self.base.copy())
        self.curve = apply_curve_modifier(self.obj, self.p["modifier"], self.p["curve"])

    def run(self):
        dg = bpy.context.evaluated_depsgraph_get()
        self.ev = self.obj.evaluated_get(dg)
        self.nverts = len(self.ev.data.vertices)

    def dump(self, path):
        ev = self.obj.evaluated_get(bpy.context.evaluated_depsgraph_get())
        bb.write_meshfile(path, ev.to_mesh())
        ev.to_mesh_clear()

    def finish(self):
        ev = self.obj.evaluated_get(bpy.context.evaluated_depsgraph_get())
        c = bb.mesh_counts(ev.to_mesh())
        ev.to_mesh_clear()
        bb.remove_object(self.obj)
        remove(self.curve)
        return c, {}


def text_on_curve_class():
    """TextMesh (blender_bench.py) with follow_curve set."""

    class TextOnCurve(bb.OPS["text"]["default"]):
        impl = bb.OPS["text"]["default"].impl + "; follow_curve"

        def __init__(self, base, case):
            super().__init__(base, case)
            self.spec = case["op_params"]["curve"]

        def prepare(self, i):
            super().prepare(i)
            self.path = make_curve("path", self.spec)
            self.obj.data.follow_curve = self.path

        def finish(self):
            r = super().finish()
            remove(self.path)
            return r

    return TextOnCurve


OPS = {
    "curve_to_mesh": {"default": CurveToMesh},
    "curve_deform": {"default": CurveDeform},
}
