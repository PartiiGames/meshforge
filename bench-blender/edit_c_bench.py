# SPDX-License-Identifier: MIT OR Apache-2.0
#
# meshforge vs Blender: wave-6 edit cases (edit-c track): edge slide, vertex
# slide, proportional editing, knife, knife project, bridge (open chains,
# curves, merge), dissolve on open borders and limited dissolve with
# delimits. Imported by blender_bench.py, which merges OPS and GENERATORS
# into its own tables.
#
# Clean-room note: our own code; it drives Blender only through its public
# Python API (bpy / bmesh), with operator names and parameters taken from
# the Blender manual and API docs. No Blender source code was read or copied.

import math

import bmesh
import bpy
import numpy as np

import __main__ as bb  # blender_bench.py, run as the script
import edit_bench as eb


def gen_two_tubes(segments, rows, radius=1.0, bend=3.0, length=2.0):
    """Two open tubes at a right angle around the bend's centre (the
    origin): A runs along Z below z = 0 at x = bend, B along X left of
    x = 0 at z = bend. A quarter torus of radius `bend` joins them.
    Vertices ring by ring, tube A first (its last ring at z = 0), then B
    (its first ring at x = 0)."""
    s, r = int(segments), int(rows)
    ang = 2.0 * np.pi * np.arange(s) / s
    c, n = np.cos(ang) * radius, np.sin(ang) * radius
    pos = []
    for k in range(r + 1):
        z = -length * (1.0 - k / r)
        pos.append(np.stack([bend + c, n, np.full(s, z)], axis=1))
    for k in range(r + 1):
        x = -length * k / r
        pos.append(np.stack([np.full(s, x), n, bend + c], axis=1))
    corners = []
    i = np.arange(s)
    j = (i + 1) % s
    for t in range(2):
        for k in range(r):
            a = (t * (r + 1) + k) * s
            corners.append(np.stack([a + i, a + j, a + s + j, a + s + i], axis=1))
    corners = np.concatenate(corners).reshape(-1)
    return np.concatenate(pos).astype(np.float32), np.full(2 * r * s, 4), corners


GENERATORS = {"two_tubes": gen_two_tubes}


def _view():
    """The slides need a 3D view to start; the default screen has one."""
    w = bpy.context.window_manager.windows[0]
    a = next(a for a in w.screen.areas if a.type == "VIEW_3D")
    r = next(r for r in a.regions if r.type == "WINDOW")
    return bpy.context.temp_override(window=w, area=a, region=r)


def _done(r, what):
    if "FINISHED" not in r:
        raise RuntimeError("%s returned %r" % (what, r))


def _planar_uvs(me):
    """UVs equal to the vertices' x and y."""
    co = np.empty(len(me.vertices) * 3, dtype=np.float32)
    me.vertices.foreach_get("co", co)
    vi = np.empty(len(me.loops), dtype=np.int64)
    me.loops.foreach_get("vertex_index", vi)
    uv = me.uv_layers.new(name="UVMap")
    uv.uv.foreach_set("vector", co.reshape(-1, 3)[vi][:, :2].reshape(-1))


def _uv_drift(me):
    """Largest distance of a corner's UV from its vertex's x and y."""
    co = np.empty(len(me.vertices) * 3, dtype=np.float32)
    me.vertices.foreach_get("co", co)
    vi = np.empty(len(me.loops), dtype=np.int64)
    me.loops.foreach_get("vertex_index", vi)
    uv = np.empty(len(me.loops) * 2, dtype=np.float32)
    me.uv_layers.active.uv.foreach_get("vector", uv)
    d = uv.reshape(-1, 2) - co.reshape(-1, 3)[vi][:, :2]
    return float(np.sqrt((d * d).sum(axis=1)).max())


class _ZeroFactor:
    """The zero-effect call: the same selection and options, factor 0."""

    zero_what = "the same call with factor / offset 0"

    def prepare_zero(self, i):
        self.prepare(i)
        self.kept, self.p = self.p, dict(self.p, factor=0.0, translate=(0.0, 0.0, 0.0))

    def zero(self):
        self.run()

    def finish_zero(self):
        self.p = self.kept
        bpy.ops.object.mode_set(mode="OBJECT")
        bb.remove_object(self.obj)


class _VertsOp(_ZeroFactor, eb._EditModeOp):
    """Edit mode with the vertices `ids()` selected (untimed)."""

    mode = "VERT"
    uvs = False

    def prepare(self, i):
        self.obj = bb.new_object(self.case["name"], self.base.copy())
        if self.uvs:
            _planar_uvs(self.obj.data)
        bpy.ops.object.mode_set(mode="EDIT")
        bpy.ops.mesh.select_mode(type=self.mode)
        bpy.ops.mesh.select_all(action="DESELECT")
        bm = bmesh.from_edit_mesh(self.obj.data)
        self.pick(bm)
        bm.select_flush_mode()
        bmesh.update_edit_mesh(self.obj.data)

    def pick(self, bm):
        bm.verts.ensure_lookup_table()
        for k in self.ids():
            bm.verts[k].select_set(True)

    def finish(self):
        c, extra = super().finish()
        return c, extra


class _Uv(_VertsOp):
    uvs = True

    def finish(self):
        if self.obj.mode != "OBJECT":
            bpy.ops.object.mode_set(mode="OBJECT")
        d = _uv_drift(self.obj.data)
        c, extra = super().finish()
        extra["uv_drift_max"] = d
        return c, extra


class EdgeSlide(_Uv):
    """Every `every`-th column of a grid's vertical edge lines."""

    mode = "EDGE"
    impl = "bpy.ops.transform.edge_slide (correct_uv on, use_clamp on)"

    def pick(self, bm):
        n = int(self.case["input"]["params"]["n"])
        k = int(self.p["every"])
        for e in bm.edges:
            a, b = e.verts[0].index, e.verts[1].index
            i = a % (n + 1)
            if i == b % (n + 1) and i % k == k // 2:
                e.select_set(True)

    def run(self):
        with _view():
            _done(bpy.ops.transform.edge_slide(value=float(self.p["factor"]), use_even=bool(self.p.get("even", False)),
                                               use_clamp=True, correct_uv=True), "edge_slide")


class VertexSlide(_Uv):
    impl = "bpy.ops.transform.vert_slide (correct_uv on, use_clamp on)"

    def ids(self):
        n = int(self.case["input"]["params"]["n"])
        k = int(self.p["every"])
        return [j * (n + 1) + i for j in range(k // 2, n, k) for i in range(k // 2, n, k)]

    def run(self):
        with _view():
            _done(bpy.ops.transform.vert_slide(value=float(self.p["factor"]), use_even=False, use_clamp=True,
                                               correct_uv=True), "vert_slide")


class Proportional(_VertsOp):
    impl = "bpy.ops.transform.translate (use_proportional_edit, SMOOTH)"

    def ids(self):
        return [int(v) for v in self.p["vertices"]]

    def run(self):
        _done(bpy.ops.transform.translate(
            value=tuple(float(x) for x in self.p["translate"]), use_proportional_edit=True,
            proportional_edit_falloff=self.p.get("falloff", "smooth").upper(),
            proportional_size=float(self.p["radius"]),
            use_proportional_connected=bool(self.p.get("connected", False))), "translate")

    def finish(self):
        if self.case["input"]["generator"] != "grid":
            return super().finish()
        # On a flat grid the way over the surface is the straight line: the
        # exact result is known.
        if self.obj.mode != "OBJECT":
            bpy.ops.object.mode_set(mode="OBJECT")
        q, p = (np.empty(len(me.vertices) * 3, dtype=np.float32) for me in (self.base, self.obj.data))
        self.base.vertices.foreach_get("co", q)
        self.obj.data.vertices.foreach_get("co", p)
        q, p = q.reshape(-1, 3).astype(np.float64), p.reshape(-1, 3).astype(np.float64)
        d = np.linalg.norm(q - q[self.ids()[0]], axis=1)
        s = np.maximum(1.0 - d / float(self.p["radius"]), 0.0)
        w = s * s * (3.0 - 2.0 * s)
        e = p - q - w[:, None] * np.array(self.p["translate"], dtype=np.float64)
        c, extra = super().finish()
        extra["flat_err_max"] = float(np.abs(e).max())
        return c, extra


def outline(p):
    """The cutter's outline points in X and Y."""
    if p["shape"] == "circle":
        n, r = int(p["points"]), float(p["radius"])
        return [(r * math.cos(2 * math.pi * (i + 0.3) / n) + 0.013, r * math.sin(2 * math.pi * (i + 0.3) / n) + 0.007)
                for i in range(n)]
    if p["shape"] == "zigzag":
        n, r = int(p["points"]), float(p["radius"])
        return [(-r + 2 * r * i / (n - 1), (0.31 if i % 2 else -0.27) * r) for i in range(n)]
    raise ValueError("unknown shape %r" % p["shape"])


class Knife(eb._EditModeOp):
    """The knife tools need a mouse or a viewport, so the same cut is made
    with Intersect (Knife): the outline as a wall through the surface,
    joined in and selected untimed; only the cut is timed. The wall (faces
    off the surface) is deleted untimed before the result is measured."""

    impl = "bpy.ops.mesh.intersect (SELECT_UNSELECT, separate NONE, solver FLOAT); the outline is a wall of quads"

    zero_what = "the same call, the wall beside the surface"

    def prepare_zero(self, i):
        self.prepare(i, 10.0)

    def zero(self):
        self.run()

    def finish_zero(self):
        bpy.ops.object.mode_set(mode="OBJECT")
        bb.remove_object(self.obj)

    def prepare(self, i, aside=0.0):
        out = [(x + aside, y) for x, y in outline(self.p)]
        m = len(out)
        closed = bool(self.p.get("closed", False))
        me = self.base.copy()
        self.obj = bb.new_object(self.case["name"], me)
        bpy.ops.object.mode_set(mode="EDIT")
        bpy.ops.mesh.select_mode(type="FACE")
        bpy.ops.mesh.select_all(action="DESELECT")
        bm = bmesh.from_edit_mesh(me)
        lo = [bm.verts.new((x, y, -1.0)) for x, y in out]
        hi = [bm.verts.new((x, y, 1.0)) for x, y in out]
        for k in range(m if closed else m - 1):
            q = (k + 1) % m
            bm.faces.new((lo[k], lo[q], hi[q], hi[k])).select_set(True)
        bmesh.update_edit_mesh(me)

    def run(self):
        _done(bpy.ops.mesh.intersect(mode="SELECT_UNSELECT", separate_mode="NONE", solver="FLOAT"), "intersect")

    def clean(self):
        if self.obj.mode != "OBJECT":
            bpy.ops.object.mode_set(mode="OBJECT")
        bm = bmesh.new()
        bm.from_mesh(self.obj.data)
        wall = [f for f in bm.faces if any(abs(v.co.z) > 1e-5 for v in f.verts)]
        bmesh.ops.delete(bm, geom=wall, context="FACES")
        bm.to_mesh(self.obj.data)
        bm.free()

    def dump(self, path):
        self.clean()
        bb.write_meshfile(path, self.obj.data)

    def finish(self):
        self.clean()
        return super().finish()


def _bridge(p, **kw):
    a = dict(number_cuts=int(p.get("cuts", 0)), interpolation=p.get("interpolation", "linear").upper(),
             smoothness=float(p.get("smoothness", 1.0)), twist_offset=0,
             profile_shape_factor=float(p.get("profile", 0.0)))
    a.update(kw)
    _done(bpy.ops.mesh.bridge_edge_loops(**a), "bridge_edge_loops")


class _ZeroBridge(eb.ZeroOnAPatch):
    zero_what = "the same call between two separate triangle outlines in the same mesh"

    def patch(self, bm):
        for z in (0.0, 0.5):
            v = [bm.verts.new((9.0 + 0.1 * (k == 1), 9.0 + 0.1 * (k == 2), z)) for k in range(3)]
            for k in range(3):
                bm.edges.new((v[k], v[(k + 1) % 3])).select_set(True)


class BridgeChains(_ZeroBridge, eb._BoundaryOp):
    """Only the boundary edges with both ends at y >= 0 are selected: two
    open chains."""

    impl = "bpy.ops.mesh.bridge_edge_loops (two open edge chains selected; interpolation LINEAR)"

    def prepare(self, i):
        super().prepare(i)
        bm = bmesh.from_edit_mesh(self.obj.data)
        for e in bm.edges:
            if e.select and min(v.co.y for v in e.verts) < -1e-6:
                e.select_set(False)
        bm.select_flush_mode()
        bmesh.update_edit_mesh(self.obj.data)

    def run(self):
        _bridge(self.p, smoothness=0.0)


class BridgeCurve(_ZeroBridge, eb._BoundaryOp):
    """Only the two rims at the bend are selected (z = 0 and x = 0)."""

    impl = "bpy.ops.mesh.bridge_edge_loops (the two rims at the bend selected; interpolation PATH, smoothness 1)"

    def prepare(self, i):
        super().prepare(i)
        bm = bmesh.from_edit_mesh(self.obj.data)
        for e in bm.edges:
            if e.select and not (all(abs(v.co.z) < 1e-6 for v in e.verts) or all(abs(v.co.x) < 1e-6 for v in e.verts)):
                e.select_set(False)
        bm.select_flush_mode()
        bmesh.update_edit_mesh(self.obj.data)

    def run(self):
        _bridge(self.p)

    def finish(self):
        # Distance of the new rings from the quarter torus.
        if self.obj.mode != "OBJECT":
            bpy.ops.object.mode_set(mode="OBJECT")
        co = np.empty(len(self.obj.data.vertices) * 3, dtype=np.float32)
        self.obj.data.vertices.foreach_get("co", co)
        co = co.reshape(-1, 3).astype(np.float64)[len(self.base.vertices):]
        q = self.case["input"]["params"]
        d = np.abs(np.hypot(np.hypot(co[:, 0], co[:, 2]) - float(q["bend"]), co[:, 1]) - float(q["radius"]))
        c, extra = super().finish()
        extra["torus_err_max"] = float(d.max())
        extra["torus_err_mean"] = float(d.mean())
        return c, extra


class BridgeMerge(_ZeroBridge, eb._BoundaryOp):
    impl = "bpy.ops.mesh.bridge_edge_loops (boundary edges selected; use_merge, merge_factor)"

    def run(self):
        _bridge(self.p, use_merge=True, merge_factor=float(self.p.get("merge_at", 0.5)))


class DelimitDissolve(eb.ZeroOnAPatch, eb._EditModeOp):
    """Seams on every `seam_every`-th vertical line, one material per
    `material_every` rows (both set untimed)."""

    impl = "bpy.ops.mesh.dissolve_limited (all selected, delimit NORMAL, SEAM, MATERIAL)"

    def prepare(self, i):
        n = int(self.case["input"]["params"]["n"])
        s, m = int(self.p["seam_every"]), int(self.p["material_every"])
        me = self.base.copy()
        ev = np.empty(len(me.edges) * 2, dtype=np.int64)
        me.edges.foreach_get("vertices", ev)
        ev = ev.reshape(-1, 2) % (n + 1)
        seam = (ev[:, 0] == ev[:, 1]) & (ev[:, 0] % s == 0) & (ev[:, 0] > 0) & (ev[:, 0] < n)
        me.attributes.new("uv_seam", "BOOLEAN", "EDGE").data.foreach_set("value", seam)
        for k in range((n + m - 1) // m):
            me.materials.append(bpy.data.materials.get("m%d" % k) or bpy.data.materials.new("m%d" % k))
        me.polygons.foreach_set("material_index", (np.arange(n * n) // n // m).astype(np.int32))
        self.obj = bb.new_object(self.case["name"], me)
        bpy.ops.object.mode_set(mode="EDIT")
        bpy.ops.mesh.select_mode(type="FACE")
        bpy.ops.mesh.select_all(action="SELECT")

    def run(self):
        _done(bpy.ops.mesh.dissolve_limited(angle_limit=math.radians(float(self.p.get("angle_deg", 5.0))),
                                            use_dissolve_boundaries=False,
                                            delimit={"NORMAL", "SEAM", "MATERIAL"}), "dissolve_limited")


OPS = {
    "edge_slide": {"default": EdgeSlide},
    "vertex_slide": {"default": VertexSlide},
    "proportional_move": {"default": Proportional},
    "knife": {"default": Knife},
    "knife_project": {"default": Knife},
    "bridge_chains": {"default": BridgeChains},
    "bridge_curve": {"default": BridgeCurve},
    "bridge_merge": {"default": BridgeMerge},
    "limited_dissolve_delimit": {"default": DelimitDissolve},
}
