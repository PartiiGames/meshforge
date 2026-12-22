# SPDX-License-Identifier: MIT OR Apache-2.0
#
# meshforge vs Blender: the Weld, Smooth and Cast modifiers (mod-weld track),
# one modifier on a fresh object, evaluated through the depsgraph. Imported by
# blender_bench.py, which merges OPS and GENERATORS into its own tables.
#
# Clean-room note: our own code; it drives Blender only through its public
# Python API (bpy), with modifier names and properties taken from the Blender
# manual and Python API reference. No Blender source code was read or copied.

import bpy
import numpy as np

import __main__ as bb  # blender_bench.py, run as the script


def gen_grid_split_noisy(n, size=2.0, noise=1e-4, seed=0):
    """grid_split (every face owns its 4 corners) with corner i's coordinate
    k (its f32 value) moved by noise (2u - 1), u = (((3i + k) 2654435761 +
    97 seed) mod 2^32) / 2^32. Mirrored in crates/meshforge-bench/src/mod_weld.rs."""
    pos, sizes, corners = bb.gen_grid_split(n, size)
    i = np.arange(len(pos), dtype=np.uint64)[:, None] * np.uint64(3) + np.arange(3, dtype=np.uint64)[None, :]
    h = (i * np.uint64(2654435761) + np.uint64(int(seed) * 97)) % np.uint64(1 << 32)
    off = float(noise) * (2.0 * h.astype(np.float64) / 4294967296.0 - 1.0)
    p32 = pos.astype(np.float32).astype(np.float64)
    return (p32 + off).astype(np.float32).astype(np.float64), sizes, corners


GENERATORS = {
    "grid_split_noisy": gen_grid_split_noisy,
}


def _axes(m, p):
    a = p.get("axes", "xyz")
    m.use_x, m.use_y, m.use_z = ("x" in a, "y" in a, "z" in a)


class OneModifier:
    """A fresh object with one modifier (untimed, prepare); the evaluated
    depsgraph (timed, run); the evaluated mesh through to_mesh() (untimed,
    dump / finish)."""

    def __init__(self, base, case):
        self.base = base
        self.case = case
        self.p = case["op_params"]
        self.op = case["op"]
        self.impl = {
            "mod_weld": "Weld modifier (merge_threshold, mode) on the evaluated depsgraph",
            "mod_smooth": "Smooth modifier (factor, iterations, use_x/y/z) on the evaluated depsgraph",
            "mod_cast": "Cast modifier (cast_type, factor, radius, size, use_radius_as_size, use_x/y/z; no control object) on the evaluated depsgraph",
        }[self.op]

    def prepare(self, i):
        p = self.p
        self.obj = bb.new_object(self.case["name"], self.base.copy())
        o = self.obj
        if self.op == "mod_weld":
            m = o.modifiers.new("weld", "WELD")
            m.merge_threshold = float(p.get("distance", 1e-3))
            m.mode = p.get("mode", "all").upper()
        elif self.op == "mod_smooth":
            m = o.modifiers.new("smooth", "SMOOTH")
            m.factor = float(p.get("factor", 0.5))
            m.iterations = int(p.get("repeat", 1))
            _axes(m, p)
        else:
            m = o.modifiers.new("cast", "CAST")
            m.cast_type = p.get("shape", "sphere").upper()
            m.factor = float(p.get("factor", 0.5))
            m.radius = float(p.get("radius", 0.0))
            m.size = float(p.get("size", 0.0))
            m.use_radius_as_size = bool(p.get("size_from_radius", True))
            _axes(m, p)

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
        ev.to_mesh_clear()
        bb.remove_object(self.obj)
        return c, {}


OPS = {
    "mod_weld": {"default": OneModifier},
    "mod_smooth": {"default": OneModifier},
    "mod_cast": {"default": OneModifier},
}
