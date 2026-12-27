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


import numpy as np


def gen_uv_sphere_cut(segments, rings, radius=1.0, drop_rows=()):
    """uv_sphere with whole face rows dropped (row 0: the north fan, row k:
    the quads between rings k and k+1, row rings-1: the south fan), then
    unused vertices removed keeping the order of the rest."""
    pos, sizes, corners = bb.gen_uv_sphere(segments, rings, radius)
    s, r = int(segments), int(rings)
    row = np.repeat(np.arange(r), s)  # face row of each face, in face order
    keep = ~np.isin(row, np.asarray(list(drop_rows), dtype=np.int64))
    starts = np.zeros(len(sizes), dtype=np.int64)
    starts[1:] = np.cumsum(sizes)[:-1]
    kept = [corners[starts[f]:starts[f] + sizes[f]] for f in np.nonzero(keep)[0]]
    used = np.zeros(len(pos), dtype=bool)
    for c in kept:
        used[c] = True
    remap = np.cumsum(used) - 1
    new_corners = np.concatenate([remap[c] for c in kept])
    return pos[used], sizes[keep], new_corners


bb.GENERATORS["uv_sphere_cut"] = gen_uv_sphere_cut


def _select_boundary():
    bpy.ops.mesh.select_all(action="DESELECT")
    bpy.ops.mesh.select_mode(type="EDGE")
    bpy.ops.mesh.select_non_manifold(extend=False, use_wire=False, use_boundary=True,
                                     use_multi_face=False, use_non_contiguous=False, use_verts=False)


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


class ZeroOnAPatch:
    """The zero-effect call of an operator that needs something to work on:
    the same call on a small separate part (`patch`) added to the mesh,
    only that part selected (both untimed)."""

    zero_what = "the same call on a separate patch of 4 quads in the same mesh"

    def patch(self, bm):
        """A 2 x 2 quad patch off the surface; selects what `run` works on."""
        v = [bm.verts.new((9.0 + 0.1 * (k % 3), 9.0 + 0.1 * (k // 3), 0.0)) for k in range(9)]
        for a in (0, 1, 3, 4):
            bm.faces.new((v[a], v[a + 1], v[a + 4], v[a + 3])).select_set(True)

    def prepare_zero(self, i):
        self.prepare(i)
        bpy.ops.mesh.select_all(action="DESELECT")
        bm = bmesh.from_edit_mesh(self.obj.data)
        self.patch(bm)
        bmesh.update_edit_mesh(self.obj.data)

    def zero(self):
        self.run()

    def finish_zero(self):
        bpy.ops.object.mode_set(mode="OBJECT")
        bb.remove_object(self.obj)


class _BoundaryOp(_EditModeOp):
    """Edit mode with every open boundary edge selected (untimed)."""

    def prepare(self, i):
        self.obj = bb.new_object(self.case["name"], self.base.copy())
        bpy.ops.object.mode_set(mode="EDIT")
        _select_boundary()


class Bridge(_BoundaryOp):
    impl = "bpy.ops.mesh.bridge_edge_loops (boundary edges selected; interpolation LINEAR, smoothness 0)"

    def run(self):
        r = bpy.ops.mesh.bridge_edge_loops(number_cuts=int(self.p.get("cuts", 0)), interpolation="LINEAR",
                                           smoothness=0.0, twist_offset=int(self.p.get("twist", 0)))
        if "FINISHED" not in r:
            raise RuntimeError("bridge_edge_loops returned %r" % (r,))


class FillNgon(_BoundaryOp):
    impl = "bpy.ops.mesh.edge_face_add (boundary loop selected: Make Face)"

    def run(self):
        r = bpy.ops.mesh.edge_face_add()
        if "FINISHED" not in r:
            raise RuntimeError("edge_face_add returned %r" % (r,))


class FillTriangles(_BoundaryOp):
    impl = "bpy.ops.mesh.fill (boundary loop selected, use_beauty)"

    def run(self):
        r = bpy.ops.mesh.fill(use_beauty=bool(self.p.get("beauty", True)))
        if "FINISHED" not in r:
            raise RuntimeError("mesh.fill returned %r" % (r,))


class GridFill(_BoundaryOp):
    impl = "bpy.ops.mesh.fill_grid (boundary loop selected; span, offset, use_interp_simple off)"

    def run(self):
        r = bpy.ops.mesh.fill_grid(span=int(self.p["span"]), offset=int(self.p.get("offset", 0)),
                                   use_interp_simple=False)
        if "FINISHED" not in r:
            raise RuntimeError("fill_grid returned %r" % (r,))


class FillFan(_BoundaryOp):
    impl = "bpy.ops.mesh.edge_face_add then bpy.ops.mesh.poke (center_mode MEDIAN, offset 0): Make Face, then a fan"

    def run(self):
        r = bpy.ops.mesh.edge_face_add()
        if "FINISHED" not in r:
            raise RuntimeError("edge_face_add returned %r" % (r,))
        r = bpy.ops.mesh.poke(offset=0.0, use_relative_offset=False, center_mode="MEDIAN")
        if "FINISHED" not in r:
            raise RuntimeError("poke returned %r" % (r,))


class BridgeFaces(_EditModeOp):
    """bridge_faces: two face blocks selected (untimed: |normal[axis]| > 0.9
    and every other centroid coordinate within +-block, the rule edit.rs
    uses), then Bridge Edge Loops, which deletes them and bridges the
    holes (the manual: selected faces are removed)."""

    impl = "bpy.ops.mesh.bridge_edge_loops (two face blocks selected; interpolation LINEAR, smoothness 0)"

    def prepare(self, i):
        self.obj = bb.new_object(self.case["name"], self.base.copy())
        bpy.ops.object.mode_set(mode="EDIT")
        bpy.ops.mesh.select_mode(type="FACE")
        bpy.ops.mesh.select_all(action="DESELECT")
        bm = bmesh.from_edit_mesh(self.obj.data)
        axis, block = int(self.p.get("axis", 2)), float(self.p.get("block", 0.5))
        n = 0
        for f in bm.faces:
            c, no = f.calc_center_median(), f.normal
            if abs(no[axis]) > 0.9 and all(k == axis or abs(c[k]) < block for k in range(3)):
                f.select_set(True)
                n += 1
        bm.select_flush_mode()
        bmesh.update_edit_mesh(self.obj.data)
        self.selected = n

    def run(self):
        r = bpy.ops.mesh.bridge_edge_loops(number_cuts=int(self.p.get("cuts", 0)), interpolation="LINEAR",
                                           smoothness=0.0, twist_offset=int(self.p.get("twist", 0)))
        if "FINISHED" not in r:
            raise RuntimeError("bridge_edge_loops returned %r" % (r,))


def grid_sets(case):
    """Element sets of the dissolve cases on `grid` inputs (ids as both
    benches number them: face j*n+i, vertex j*(n+1)+i)."""
    n = int(case["input"]["params"]["n"])
    p = case.get("op_params", {})
    lo, hi = int(p.get("lo", 0)), int(p.get("hi", n))
    rule = p["rule"]
    if rule == "face_block":
        return "faces", [j * n + i for j in range(lo, hi) for i in range(lo, hi)]
    if rule == "vertical_edges_in_block":
        # Edge (i, j)-(i, j+1) for lo < i < hi, lo <= j < hi.
        return "edges", [(j * (n + 1) + i, (j + 1) * (n + 1) + i)
                         for j in range(lo, hi) for i in range(lo + 1, hi)]
    if rule == "verts_every":
        k = int(p["every"])
        return "verts", [j * (n + 1) + i for j in range(k, n, k) for i in range(k, n, k)]
    if rule == "verts_every_border":
        k = int(p["every"])
        return "verts", [j * (n + 1) + i for j in range(0, n + 1, k) for i in range(0, n + 1, k)]
    raise ValueError("unknown rule %r" % rule)


class _GridSelOp(_EditModeOp):
    """Selects one element set by id (untimed), then times the operator."""

    def __init__(self, base, case):
        super().__init__(base, case)
        self.kind, self.ids = grid_sets(case)

    def prepare(self, i):
        self.obj = bb.new_object(self.case["name"], self.base.copy())
        bpy.ops.object.mode_set(mode="EDIT")
        mode = {"faces": "FACE", "edges": "EDGE", "verts": "VERT"}[self.kind]
        bpy.ops.mesh.select_mode(type=mode)
        bpy.ops.mesh.select_all(action="DESELECT")
        bm = bmesh.from_edit_mesh(self.obj.data)
        if self.kind == "faces":
            bm.faces.ensure_lookup_table()
            for k in self.ids:
                bm.faces[k].select_set(True)
        elif self.kind == "verts":
            bm.verts.ensure_lookup_table()
            for k in self.ids:
                bm.verts[k].select_set(True)
        else:
            bm.verts.ensure_lookup_table()
            want = set((min(a, b), max(a, b)) for a, b in self.ids)
            for e in bm.edges:
                a, b = e.verts[0].index, e.verts[1].index
                if (min(a, b), max(a, b)) in want:
                    e.select_set(True)
        bm.select_flush_mode()
        bmesh.update_edit_mesh(self.obj.data)


class DissolveFaces(_GridSelOp):
    impl = "bpy.ops.mesh.dissolve_faces (use_verts off)"

    def run(self):
        bpy.ops.mesh.dissolve_faces(use_verts=False)


class DissolveEdges(_GridSelOp):
    impl = "bpy.ops.mesh.dissolve_edges (use_verts off, use_face_split off)"

    def run(self):
        bpy.ops.mesh.dissolve_edges(use_verts=False, use_face_split=False)


class DissolveVerts(ZeroOnAPatch, _GridSelOp):
    impl = "bpy.ops.mesh.dissolve_verts (use_face_split off, use_boundary_tear off)"

    def patch(self, bm):
        super().patch(bm)
        for f in bm.faces:
            f.select_set(False)
        bm.verts.ensure_lookup_table()
        bm.verts[len(bm.verts) - 5].select_set(True)

    def run(self):
        bpy.ops.mesh.dissolve_verts(use_face_split=False, use_boundary_tear=False)


class LimitedDissolve(_EditModeOp):
    impl = "bpy.ops.mesh.dissolve_limited (all selected, delimit NORMAL)"

    def run(self):
        bpy.ops.mesh.dissolve_limited(angle_limit=math.radians(float(self.p.get("angle_deg", 5.0))),
                                      use_dissolve_boundaries=False, delimit={"NORMAL"})


OPS = {
    "bisect": {"default": Bisect},
    "bridge": {"default": Bridge},
    "fill": {"default": FillTriangles, "ngon": FillNgon},
    "fill_ngon": {"default": FillNgon},
    "fill_fan": {"default": FillFan},
    "bridge_faces": {"default": BridgeFaces},
    "grid_fill": {"default": GridFill},
    "dissolve_faces": {"default": DissolveFaces},
    "dissolve_edges": {"default": DissolveEdges},
    "dissolve_verts": {"default": DissolveVerts},
    "limited_dissolve": {"default": LimitedDissolve},
}
