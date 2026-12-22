# SPDX-License-Identifier: MIT OR Apache-2.0
#
# meshforge vs Blender: the deform modifiers (mod-deform track): Simple Deform
# (twist, bend, taper, stretch), Lattice and Wave, each evaluated as a
# one-modifier stack. Imported by blender_bench.py, which merges OPS and
# GENERATORS into its own tables; also used by deform_fixtures.py.
#
# The case's op_params.modifier is meshforge's own modifier JSON (the
# command API's "simple_deform" / "lattice" / "wave" objects); apply_wire()
# below maps it onto Blender's modifiers, with the origin as an empty and the
# lattice as a lattice object spanning the bounds.
#
# Clean-room note: our own code; it drives Blender only through its public
# Python API (bpy), with modifier names and properties taken from the
# Blender manual and Python API reference. No Blender source code was read
# or copied.

import math

import bpy
import numpy as np

import __main__ as bb  # blender_bench.py, run as the script


def gen_bar(segments, rings, length=4.0, half=0.25):
    """A square bar along z: rings k = 0..rings at z = -length/2 + length k / rings,
    each 4 * segments vertices going counter-clockwise seen from +z from
    (-half, -half): along +x (y = -half), +y (x = half), -x, -y, segments
    steps per side; vertex (k, i) at 4 segments k + i. Side quads
    [(k, i), (k, i+1), (k+1, i+1), (k+1, i)] ring by ring, then the two caps
    as single n-gons (bottom reversed, facing -z; top in ring order).
    Mirrored in crates/meshforge-bench/src/deform.rs."""
    m, r = int(segments), int(rings)
    s = 4 * m
    t = np.arange(m) / m
    h = float(half)
    side = [np.stack([-h + 2 * h * t, np.full(m, -h)], 1),
            np.stack([np.full(m, h), -h + 2 * h * t], 1),
            np.stack([h - 2 * h * t, np.full(m, h)], 1),
            np.stack([np.full(m, -h), h - 2 * h * t], 1)]
    ring = np.vstack(side)
    z = -float(length) / 2 + float(length) * np.arange(r + 1) / r
    pos = np.empty(((r + 1) * s, 3))
    pos[:, 0] = np.tile(ring[:, 0], r + 1)
    pos[:, 1] = np.tile(ring[:, 1], r + 1)
    pos[:, 2] = np.repeat(z, s)
    k = np.repeat(np.arange(r), s)
    i = np.tile(np.arange(s), r)
    a = k * s + i
    b = k * s + (i + 1) % s
    quads = np.stack([a, b, b + s, a + s], 1).ravel()
    bottom = np.arange(s)[::-1]
    top = r * s + np.arange(s)
    corners = np.concatenate([quads, bottom, top])
    sizes = np.concatenate([np.full(r * s, 4), [s, s]])
    return pos, sizes, corners


GENERATORS = {
    "bar": gen_bar,
}

INTERP = {
    "bspline": "KEY_BSPLINE",
    "linear": "KEY_LINEAR",
    "catmull_rom": "KEY_CATMULL_ROM",
    "cardinal": "KEY_CARDINAL",
}


def _link(obj):
    bpy.context.scene.collection.objects.link(obj)
    return obj


def bbox(obj):
    co = np.empty(len(obj.data.vertices) * 3)
    obj.data.vertices.foreach_get("co", co)
    co = co.reshape(-1, 3)
    return co.min(axis=0), co.max(axis=0)


def apply_wire(obj, w):
    """Adds Blender's modifier for meshforge modifier JSON `w` to `obj`.
    Returns the helper objects it made (origin empty, lattice object)."""
    t = w["type"]
    helpers = []
    if t == "simple_deform":
        m = obj.modifiers.new("deform", "SIMPLE_DEFORM")
        mode = w["mode"]
        m.deform_method = mode.upper()
        m.deform_axis = w.get("axis", "x").upper()
        if mode in ("twist", "bend"):
            m.angle = math.radians(float(w.get("angle_deg", 45.0)))
        else:
            m.factor = float(w.get("factor", 0.785398))
        m.limits = tuple(float(x) for x in w.get("limits", [0.0, 1.0]))
        for a in w.get("lock", []):
            setattr(m, "lock_" + a, True)
        o = w.get("origin", [0.0, 0.0, 0.0])
        r = w.get("origin_rotate_deg", [0.0, 0.0, 0.0])
        if any(o) or any(r):
            e = _link(bpy.data.objects.new("deform_origin", None))
            e.location = tuple(float(x) for x in o)
            e.rotation_mode = "XYZ"
            e.rotation_euler = tuple(math.radians(float(x)) for x in r)
            m.origin = e
            helpers.append(e)
    elif t == "lattice":
        res = [int(x) for x in w.get("resolution", [2, 2, 2])]
        lt = bpy.data.lattices.new("lattice")
        lt.points_u, lt.points_v, lt.points_w = res
        it = INTERP[w.get("interpolation", "bspline")]
        lt.interpolation_type_u = lt.interpolation_type_v = lt.interpolation_type_w = it
        lo, hi = bbox(obj)
        lo = np.array(w.get("bounds_min", lo), dtype=float)
        hi = np.array(w.get("bounds_max", hi), dtype=float)
        rest = np.array([tuple(p.co) for p in lt.points])
        span = rest.max(axis=0) - rest.min(axis=0)  # (n - 1) per axis
        # An axis with no extent (a flat mesh): any thickness centred on
        # it gives meshforge's rule (middle layer); 1 keeps offsets as given.
        scale = np.where(hi - lo > 0, (hi - lo) / span, 1.0)
        lo_obj = _link(bpy.data.objects.new("lattice", lt))
        lo_obj.location = tuple((lo + hi) / 2)
        lo_obj.scale = tuple(scale)
        for p in w.get("points", []):
            i, j, k = p["index"]
            pt = lt.points[i + res[0] * (j + res[1] * k)]
            co = np.array(pt.co)
            if "offset" in p:
                d = np.array(p["offset"], dtype=float) / scale
            else:
                d = (np.array(p["position"], dtype=float) - (lo + hi) / 2) / scale - co
            pt.co_deform = tuple(co + d)
        m = obj.modifiers.new("lattice", "LATTICE")
        m.object = lo_obj
        m.strength = float(w.get("strength", 1.0))
        helpers.append(lo_obj)
    elif t == "wave":
        time = float(w.get("time", 0.0))
        bpy.context.scene.frame_set(int(math.floor(time)), subframe=time - math.floor(time))
        m = obj.modifiers.new("wave", "WAVE")
        m.height = float(w.get("height", 0.5))
        m.width = float(w.get("width", 1.5))
        m.narrowness = float(w.get("narrowness", 1.5))
        m.speed = float(w.get("speed", 0.25))
        m.time_offset = float(w.get("time_offset", 0.0))
        m.lifetime = float(w.get("lifetime", 0.0))
        m.damping_time = float(w.get("damping_time", 10.0))
        m.falloff_radius = float(w.get("falloff_radius", 0.0))
        s = w.get("start", [0.0, 0.0])
        m.start_position_x, m.start_position_y = float(s[0]), float(s[1])
        m.use_x = bool(w.get("motion_x", True))
        m.use_y = bool(w.get("motion_y", True))
        m.use_cyclic = bool(w.get("cyclic", True))
        m.use_normal = bool(w.get("along_normals", False))
        ax = w.get("normal_axes", ["x", "y", "z"])
        m.use_normal_x, m.use_normal_y, m.use_normal_z = ("x" in ax), ("y" in ax), ("z" in ax)
    else:
        raise ValueError("not a deform modifier: %s" % t)
    return helpers


class DeformModifier:
    """A fresh object with one deform modifier (untimed, prepare: the lattice
    object or origin empty too); the evaluated depsgraph (timed, run); the
    evaluated mesh through to_mesh() (untimed, dump / finish)."""

    impl = ("one deform modifier (Simple Deform, Lattice or Wave) on the evaluated depsgraph;"
            " lattice: a lattice object spanning the bounds, points moved with co_deform;"
            " wave: scene frame set to the time")

    def __init__(self, base, case):
        self.base = base
        self.case = case
        self.w = case["op_params"]["modifier"]
        self.helpers = []

    def prepare(self, i):
        self.obj = bb.new_object(self.case["name"], self.base.copy())
        self.helpers = apply_wire(self.obj, self.w)

    def run(self):
        dg = bpy.context.evaluated_depsgraph_get()
        self.ev = self.obj.evaluated_get(dg)
        self.nverts = len(self.ev.data.vertices)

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
        ev.to_mesh_clear()
        bb.remove_object(self.obj)
        for h in self.helpers:
            bpy.data.objects.remove(h)
        self.helpers = []
        return c, {}


OPS = {
    "deform_modifier": {"default": DeformModifier},
}
