# SPDX-License-Identifier: MIT OR Apache-2.0
#
# meshforge vs Blender benchmark: the Blender side.
#
# Clean-room note: this file is our own code. It only drives Blender as an
# external program through its public Python API (bpy / bmesh). No Blender
# source code was read or copied to write it.
#
# Run (one case per Blender process):
#   blender -b -t 4 --factory-startup --python blender_bench.py -- \
#       --cases cases.json --case extrude_faces --threads 4 --repeat 5 \
#       --out results.json [--startup-ms 812.1,799.4,801.0] [--mesh-out DIR]
#
# --mesh-out DIR writes, untimed, the last repeat's result mesh of each case to
# DIR/<case>.mfbq (format: crates/meshforge-bench/src/meshfile.rs; the .glb of
# gltf_export as DIR/<case>.glb) for bench-quality.
#
# Other modes:
#   ... -- --cases cases.json --list            print active case names, one per line
#   ... -- --machine-out machine.json           write machine/Blender info and exit
#
# --out accumulates: if the file exists, the entry for this case is replaced and
# the others are kept, so a runner can call Blender once per case.

import argparse
import datetime
import gc
import hashlib
import json
import math
import os
import platform
import socket
import statistics
import struct
import subprocess
import sys
import tempfile
import time

import bpy
import bmesh
import numpy as np

SCHEMA = "meshforge-bench-results/1"


# --------------------------------------------------------------------------
# Input generators. These are the reference definitions; README.md describes
# the same layouts in words so meshforge-bench can build identical meshes.
# Each returns (positions float64 [V,3], face_sizes int [F], corners int [sum]).
# --------------------------------------------------------------------------

def gen_grid(n, size=2.0, center=(0.0, 0.0, 0.0)):
    n = int(n)
    cx, cy, cz = center
    t = np.linspace(-size / 2.0, size / 2.0, n + 1)
    xs = cx + t
    ys = cy + t
    X, Y = np.meshgrid(xs, ys)  # Y varies along rows (j), X along columns (i)
    pos = np.empty(((n + 1) * (n + 1), 3))
    pos[:, 0] = X.ravel()
    pos[:, 1] = Y.ravel()
    pos[:, 2] = cz
    i = np.tile(np.arange(n), n)
    j = np.repeat(np.arange(n), n)
    v00 = j * (n + 1) + i
    corners = np.stack([v00, v00 + 1, v00 + 1 + (n + 1), v00 + (n + 1)], axis=1).ravel()
    sizes = np.full(n * n, 4)
    return pos, sizes, corners


def gen_grid_split(n, size=2.0, center=(0.0, 0.0, 0.0)):
    # Same faces as gen_grid, but every face owns its 4 vertices (duplicates).
    pos, sizes, corners = gen_grid(n, size, center)
    split_pos = pos[corners]
    split_corners = np.arange(len(corners))
    return split_pos, sizes, split_corners


def gen_cube(n=1, size=2.0):
    n = int(n)
    h = size / 2.0
    # Corner order: index = ix + 2*iy + 4*iz, coordinate = -h or +h.
    corner_pos = np.array([[(-h, h)[(k >> 0) & 1], (-h, h)[(k >> 1) & 1], (-h, h)[(k >> 2) & 1]]
                           for k in range(8)])
    # Faces in order -X, +X, -Y, +Y, -Z, +Z; corners counter-clockwise seen from outside.
    quads = [(0, 4, 6, 2), (1, 3, 7, 5), (0, 1, 5, 4), (2, 6, 7, 3), (0, 2, 3, 1), (4, 5, 7, 6)]
    if n == 1:
        return corner_pos, np.full(6, 4), np.array(quads).ravel()
    # n > 1: each side is an n x n bilinear grid; shared border vertices are welded
    # in first-seen order (side order above, then row-major within the side).
    index = {}
    pos = []
    corners = []

    def vid(p):
        key = tuple(np.round(p, 9))
        if key not in index:
            index[key] = len(pos)
            pos.append(p)
        return index[key]

    for a, b, c, d in quads:
        A, B, C, D = corner_pos[a], corner_pos[b], corner_pos[c], corner_pos[d]
        ids = np.empty((n + 1, n + 1), dtype=np.int64)
        for jj in range(n + 1):
            for ii in range(n + 1):
                u, v = ii / n, jj / n
                p = (1 - u) * (1 - v) * A + u * (1 - v) * B + u * v * C + (1 - u) * v * D
                ids[jj, ii] = vid(p)
        for jj in range(n):
            for ii in range(n):
                corners += [ids[jj, ii], ids[jj, ii + 1], ids[jj + 1, ii + 1], ids[jj + 1, ii]]
    return np.array(pos), np.full(6 * n * n, 4), np.array(corners)


def gen_uv_sphere(segments, rings, radius=1.0):
    s, r = int(segments), int(rings)
    k = np.arange(1, r)  # ring index 1..r-1, from north to south
    theta = np.pi * k / r
    phi = 2.0 * np.pi * np.arange(s) / s
    T, P = np.meshgrid(theta, phi, indexing="ij")
    ring = np.stack([np.sin(T) * np.cos(P), np.sin(T) * np.sin(P), np.cos(T)], axis=-1).reshape(-1, 3)
    pos = np.vstack([[0.0, 0.0, 1.0], ring, [0.0, 0.0, -1.0]]) * radius
    south = 1 + s * (r - 1)

    def rv(kk, jj):  # vertex on ring kk (1-based), segment jj (wraps)
        return 1 + (kk - 1) * s + (jj % s)

    jj = np.arange(s)
    top = np.stack([np.zeros(s, dtype=np.int64), rv(1, jj), rv(1, jj + 1)], axis=1)
    kk = np.repeat(np.arange(1, r - 1), s)
    j2 = np.tile(jj, r - 2)
    mid = np.stack([rv(kk, j2), rv(kk + 1, j2), rv(kk + 1, j2 + 1), rv(kk, j2 + 1)], axis=1)
    bot = np.stack([np.full(s, south), rv(r - 1, jj + 1), rv(r - 1, jj)], axis=1)
    sizes = np.concatenate([np.full(s, 3), np.full(len(mid), 4), np.full(s, 3)])
    corners = np.concatenate([top.ravel(), mid.ravel(), bot.ravel()])
    return pos, sizes, corners


def gen_cylinder(segments, radius, height, center=(0.0, 0.0, 0.0)):
    # Along z: bottom ring, then top ring; side quads, bottom cap, top cap.
    s = int(segments)
    phi = 2.0 * np.pi * np.arange(s) / s
    cx, cy, cz = center
    ring = np.stack([cx + radius * np.cos(phi), cy + radius * np.sin(phi)], axis=1)
    pos = np.vstack([np.column_stack([ring, np.full(s, cz - height / 2.0)]),
                     np.column_stack([ring, np.full(s, cz + height / 2.0)])])
    j = np.arange(s)
    k = (j + 1) % s
    sides = np.stack([j, k, s + k, s + j], axis=1).ravel()
    corners = np.concatenate([sides, j[::-1], s + j])
    sizes = np.concatenate([np.full(s, 4), [s, s]])
    return pos, sizes, corners


def gen_boolean_a(segments, rings, radius=1.0, **_):
    # Boolean cases: the first operand is a UV sphere.
    return gen_uv_sphere(segments, rings, radius)


def gen_boolean_b(generator, params):
    """Second operand of a boolean case (meshforge-bench builds the same)."""
    if generator == "uv_sphere_pair":
        pos, sizes, corners = gen_uv_sphere(params["segments"], params["rings"], params.get("radius", 1.0))
        return pos + np.asarray(params["offset"], dtype=float), sizes, corners
    if generator == "sphere_cylinder_grid":
        n, sp = int(params["grid_n"]), float(params["spacing"])
        all_pos, all_sizes, all_corners, off = [], [], [], 0
        for jj in range(n):
            for ii in range(n):
                c = ((ii - (n - 1) / 2.0) * sp, (jj - (n - 1) / 2.0) * sp, 0.0)
                pos, sizes, corners = gen_cylinder(params["cyl_segments"], params["cyl_radius"], params["cyl_height"], c)
                all_pos.append(pos)
                all_sizes.append(sizes)
                all_corners.append(corners + off)
                off += len(pos)
        return np.vstack(all_pos), np.concatenate(all_sizes), np.concatenate(all_corners)
    raise ValueError("generator %r has no second operand" % generator)


# Repository root: file inputs are paths relative to it.
REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def gen_obj_file(path):
    """A mesh file from the repository (positions and polygons only, OBJ
    corner order). Used for the CC0 body; read as numbers, never rendered."""
    pos, sizes, corners = [], [], []
    with open(os.path.join(REPO_ROOT, path)) as fh:
        for line in fh:
            t = line.split()
            if not t:
                continue
            if t[0] == "v":
                pos.append([float(x) for x in t[1:4]])
            elif t[0] == "f":
                idx = [int(w.split("/")[0]) for w in t[1:]]
                idx = [i - 1 if i > 0 else len(pos) + i for i in idx]
                sizes.append(len(idx))
                corners.extend(idx)
    return np.asarray(pos, dtype=float), np.asarray(sizes), np.asarray(corners)


GENERATORS = {
    "obj_file": gen_obj_file,
    "grid": gen_grid,
    "grid_split": gen_grid_split,
    "cube": gen_cube,
    "uv_sphere": gen_uv_sphere,
    "uv_sphere_pair": gen_boolean_a,
    "sphere_cylinder_grid": gen_boolean_a,
}


def build_mesh(name, pos, sizes, corners):
    me = bpy.data.meshes.new(name)
    me.vertices.add(len(pos))
    me.vertices.foreach_set("co", np.asarray(pos, dtype=np.float32).ravel())
    me.loops.add(len(corners))
    me.loops.foreach_set("vertex_index", np.asarray(corners, dtype=np.int32))
    me.polygons.add(len(sizes))
    starts = np.zeros(len(sizes), dtype=np.int32)
    starts[1:] = np.cumsum(sizes)[:-1]
    me.polygons.foreach_set("loop_start", starts)
    me.update(calc_edges=True)
    if me.validate(verbose=False):
        raise RuntimeError("generated mesh %s failed validation" % name)
    return me


def mesh_counts(me):
    return {"verts": len(me.vertices), "edges": len(me.edges), "faces": len(me.polygons)}


def bm_counts(bm):
    return {"verts": len(bm.verts), "edges": len(bm.edges), "faces": len(bm.faces)}


def new_object(name, me):
    obj = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(obj)
    for o in bpy.context.scene.objects:
        if o is not None and o is not obj:
            o.select_set(False)
    obj.select_set(True)
    bpy.context.view_layer.objects.active = obj
    return obj


def remove_object(obj):
    me = obj.data
    bpy.data.objects.remove(obj, do_unlink=True)
    if me is not None and me.users == 0:
        bpy.data.meshes.remove(me)


# --------------------------------------------------------------------------
# Result-mesh file (.mfbq) for the quality check, written untimed after the
# last repeat. Format: crates/meshforge-bench/src/meshfile.rs.
# --------------------------------------------------------------------------

MFBQ_NORMALS, MFBQ_UVS, MFBQ_NO_POSITIONS = 1, 2, 4


def write_meshfile(path, me, normals=False, uvs=False, positions=True):
    """Writes Blender mesh `me` as polygons (corners in polygon order).
    normals: Blender's own vertex normals. uvs: the active UV layer, stored
    v-down (glTF convention, as meshforge stores them). positions=False: only
    topology and corner data (UV cases; the geometry is the input's)."""
    nv, nf, nc = len(me.vertices), len(me.polygons), len(me.loops)
    sizes = np.empty(nf, dtype=np.int32)
    starts = np.empty(nf, dtype=np.int32)
    me.polygons.foreach_get("loop_total", sizes)
    me.polygons.foreach_get("loop_start", starts)
    # Loop index of each corner, polygon by polygon.
    first = np.zeros(nf, dtype=np.int64)
    first[1:] = np.cumsum(sizes)[:-1]
    order = np.repeat(starts.astype(np.int64) - first, sizes) + np.arange(int(sizes.sum()))
    loop_v = np.empty(nc, dtype=np.int32)
    me.loops.foreach_get("vertex_index", loop_v)
    flags = 0
    chunks = []
    if positions:
        co = np.empty(nv * 3, dtype=np.float32)
        me.vertices.foreach_get("co", co)
        chunks.append(co)
    else:
        flags |= MFBQ_NO_POSITIONS
        nv = 0
    chunks += [sizes.astype("<u4"), loop_v[order].astype("<u4")]
    if normals and positions:
        n = np.empty(len(me.vertices) * 3, dtype=np.float32)
        me.vertex_normals.foreach_get("vector", n)
        chunks.append(n)
        flags |= MFBQ_NORMALS
    if uvs:
        layer = me.uv_layers.active
        if layer is None:
            raise RuntimeError("no UV layer to write")
        uv = np.empty(nc * 2, dtype=np.float32)
        layer.data.foreach_get("uv", uv)
        uv = uv.reshape(-1, 2)[order]
        uv[:, 1] = 1.0 - uv[:, 1]
        chunks.append(uv.ravel())
        flags |= MFBQ_UVS
    with open(path, "wb") as f:
        f.write(b"MFBQ" + struct.pack("<5I", 1, nv, nf, int(sizes.sum()), flags))
        for c in chunks:
            f.write(np.ascontiguousarray(c).astype("<f4" if c.dtype.kind == "f" else "<u4").tobytes())


def write_bm(path, bm):
    me = bpy.data.meshes.new("mfbq_dump")
    bm.to_mesh(me)
    write_meshfile(path, me)
    bpy.data.meshes.remove(me)


# --------------------------------------------------------------------------
# Ops. Each op is a class with:
#   impl         : the Blender API actually timed (documented in README)
#   prepare(i)   : untimed, builds fresh state for repeat i
#   run()        : timed
#   finish()     : untimed, returns output counts and frees state
#   dump(path)   : untimed, optional: before finish() of the last repeat,
#                  writes the result mesh (write_meshfile) for bench-quality
# --------------------------------------------------------------------------

class ExtrudeFaces:
    impl = ("bmesh.ops.extrude_face_region + bmesh.ops.delete(original faces) + bmesh.ops.translate"
            " (what Extrude Faces Along Normals does, via bmesh)")

    def __init__(self, base, case):
        p = case["op_params"]
        fs = p["face_set"]
        if fs["rule"] != "block":
            raise ValueError("unsupported face_set rule %r" % fs["rule"])
        n = case["input"]["params"]["n"]
        self.face_ids = [j * n + i for j in range(fs["j_min"], fs["j_max"])
                         for i in range(fs["i_min"], fs["i_max"])]
        self.dist = float(p["distance"])
        self.base = base

    def prepare(self, i):
        self.bm = bmesh.new()
        self.bm.from_mesh(self.base)
        self.bm.faces.ensure_lookup_table()
        self.faces = [self.bm.faces[k] for k in self.face_ids]
        # The input grid is planar, so every selected face has the same normal;
        # moving along it equals Blender's "Extrude Faces Along Normals" here.
        nrm = self.faces[0].normal
        self.vec = (nrm.x * self.dist, nrm.y * self.dist, nrm.z * self.dist)

    def run(self):
        ret = bmesh.ops.extrude_face_region(self.bm, geom=self.faces, use_keep_orig=False)
        # extrude_face_region leaves the original faces in place; the edit-mode
        # operator removes them, so we do too (their interior verts/edges go with them).
        bmesh.ops.delete(self.bm, geom=self.faces, context="FACES")
        verts = [e for e in ret["geom"] if isinstance(e, bmesh.types.BMVert)]
        bmesh.ops.translate(self.bm, vec=self.vec, verts=verts)

    def dump(self, path):
        write_bm(path, self.bm)

    def finish(self):
        c = bm_counts(self.bm)
        self.bm.free()
        return c, {}


class ExtrudeFacesEditMode:
    impl = "bpy.ops.mesh.extrude_region_shrink_fatten (edit mode)"

    def __init__(self, base, case):
        self.inner = ExtrudeFaces(base, case)
        self.base = base

    def prepare(self, i):
        self.obj = new_object("extrude", self.base.copy())
        bpy.ops.object.mode_set(mode="EDIT")
        bpy.ops.mesh.select_mode(type="FACE")
        bpy.ops.mesh.select_all(action="DESELECT")
        bm = bmesh.from_edit_mesh(self.obj.data)
        bm.faces.ensure_lookup_table()
        for k in self.inner.face_ids:
            bm.faces[k].select_set(True)
        bm.select_flush_mode()
        bmesh.update_edit_mesh(self.obj.data)

    def run(self):
        bpy.ops.mesh.extrude_region_shrink_fatten(
            TRANSFORM_OT_shrink_fatten={"value": self.inner.dist, "use_even_offset": False})

    def dump(self, path):
        bpy.ops.object.mode_set(mode="OBJECT")
        write_meshfile(path, self.obj.data)

    def finish(self):
        bpy.ops.object.mode_set(mode="OBJECT")
        c = mesh_counts(self.obj.data)
        remove_object(self.obj)
        return c, {}


class ModifierApply:
    """Shared by subdivide_cc and mirror: add a modifier (untimed), apply it (timed)."""
    impl = None

    def __init__(self, base, case):
        self.base = base
        self.case = case

    def setup_modifier(self, obj):
        raise NotImplementedError

    def prepare(self, i):
        self.obj = new_object("mod", self.base.copy())
        self.mod = self.setup_modifier(self.obj)

    def run(self):
        bpy.ops.object.modifier_apply(modifier=self.mod.name)

    def dump(self, path):
        write_meshfile(path, self.obj.data)

    def finish(self):
        c = mesh_counts(self.obj.data)
        remove_object(self.obj)
        return c, {}


class SubdivideCC(ModifierApply):
    impl = "Subdivision Surface modifier (Catmull-Clark, use_limit_surface=False) + bpy.ops.object.modifier_apply"

    def setup_modifier(self, obj):
        p = self.case["op_params"]
        m = obj.modifiers.new("subsurf", "SUBSURF")
        m.subdivision_type = "CATMULL_CLARK"
        m.levels = int(p["levels"])
        m.render_levels = int(p["levels"])
        m.use_limit_surface = bool(p.get("limit_surface", False))
        m.use_creases = False
        m.use_custom_normals = False
        return m


class Mirror(ModifierApply):
    impl = "Mirror modifier (axis X, merge on) + bpy.ops.object.modifier_apply"

    def setup_modifier(self, obj):
        p = self.case["op_params"]
        if p["axis"] != "x" or any(p["plane_origin"]):
            raise ValueError("only x mirror about the origin is supported")
        m = obj.modifiers.new("mirror", "MIRROR")
        m.use_axis = (True, False, False)
        m.use_bisect_axis = (False, False, False)
        m.use_mirror_merge = bool(p["merge"])
        m.merge_threshold = float(p["merge_distance"])
        m.use_clip = False
        return m


class Decimate(ModifierApply):
    impl = ("Decimate modifier (Collapse, use_collapse_triangulate=True, no symmetry)"
            " + bpy.ops.object.modifier_apply")

    def setup_modifier(self, obj):
        p = self.case["op_params"]
        if p.get("method", "collapse") != "collapse":
            raise ValueError("only method = collapse is supported")
        m = obj.modifiers.new("decimate", "DECIMATE")
        m.decimate_type = "COLLAPSE"
        m.ratio = float(p["ratio"])
        # Keep the result triangulated (meshforge outputs triangles), so
        # face counts compare triangle for triangle.
        m.use_collapse_triangulate = bool(p.get("triangulate", True))
        m.use_symmetry = False
        return m


class Bevel(ModifierApply):
    impl = "Bevel modifier (edges, limit method ANGLE, offset width) + bpy.ops.object.modifier_apply"

    def setup_modifier(self, obj):
        p = self.case["op_params"]
        es = p["edge_set"]
        if p.get("target", "edges") != "edges" or es.get("rule") != "sharper_than_deg":
            raise ValueError("only target=edges with edge_set.rule=sharper_than_deg is supported")
        m = obj.modifiers.new("bevel", "BEVEL")
        m.affect = "EDGES"
        m.offset_type = "OFFSET"
        m.width = float(p["offset"])
        m.segments = int(p["segments"])
        m.profile = float(p.get("profile", 0.5))
        m.limit_method = "ANGLE"
        m.angle_limit = math.radians(float(es["deg"]))
        m.use_clamp_overlap = bool(p.get("clamp", True))
        m.harden_normals = False
        return m


class MergeByDistance:
    impl = "bmesh.ops.remove_doubles (same op as Mesh > Clean Up > Merge by Distance)"

    def __init__(self, base, case):
        self.base = base
        self.dist = float(case["op_params"]["distance"])

    def prepare(self, i):
        self.bm = bmesh.new()
        self.bm.from_mesh(self.base)

    def run(self):
        bmesh.ops.remove_doubles(self.bm, verts=self.bm.verts, dist=self.dist)

    def dump(self, path):
        write_bm(path, self.bm)

    def finish(self):
        c = bm_counts(self.bm)
        self.bm.free()
        return c, {}


class VertexNormals:
    impl = "Mesh.vertex_normals (Mesh normals cache, recomputed after a positions change)"

    def __init__(self, base, case):
        self.base = base

    def prepare(self, i):
        # Touch one position through RNA; this tags positions changed and drops
        # the cached face/vertex normals, so run() recomputes all of them.
        v = self.base.vertices[0]
        v.co = v.co
        self.base.update()

    def run(self):
        self.base.vertex_normals[0].vector

    def dump(self, path):
        write_meshfile(path, self.base, normals=True)

    def finish(self):
        return mesh_counts(self.base), {}


class GltfExport:
    impl = "bpy.ops.export_scene.gltf (bundled glTF 2.0 add-on, GLB)"

    def __init__(self, base, case):
        self.base = base
        self.p = case["op_params"]
        self.obj = new_object("gltf_grid", base)
        self.tmpdir = tempfile.mkdtemp(prefix="meshforge-bench-")
        self.path = os.path.join(self.tmpdir, "out.glb")
        wanted = {
            "filepath": self.path,
            "export_format": "GLB",
            "use_selection": False,
            "export_apply": False,
            "export_normals": bool(self.p["normals"]),
            "export_texcoords": bool(self.p["uvs"]),
            "export_materials": "EXPORT" if self.p["materials"] else "NONE",
            "export_yup": bool(self.p["y_up"]),
            "export_draco_mesh_compression_enable": False,
            "export_animations": False,
            "export_skins": False,
            "export_morph": False,
            "export_cameras": False,
            "export_lights": False,
            "export_extras": False,
            "export_tangents": False,
            "export_attributes": False,
            "export_vertex_color": "NONE",
        }
        props = bpy.ops.export_scene.gltf.get_rna_type().properties.keys()
        self.kwargs = {k: v for k, v in wanted.items() if k in props}
        self.skipped_kwargs = sorted(set(wanted) - set(self.kwargs))

    def prepare(self, i):
        if os.path.exists(self.path):
            os.remove(self.path)

    def run(self):
        bpy.ops.export_scene.gltf(**self.kwargs)

    def dump(self, path):
        import shutil
        write_meshfile(path, self.base)
        shutil.copyfile(self.path, path[:-len(".mfbq")] + ".glb")

    def finish(self):
        extra = {"glb_bytes": os.path.getsize(self.path)}
        extra.update(glb_summary(self.path))
        if self.skipped_kwargs:
            extra["exporter_kwargs_not_available"] = self.skipped_kwargs
        os.remove(self.path)
        return mesh_counts(self.base), extra

    def close(self):
        try:
            os.rmdir(self.tmpdir)
        except OSError:
            pass


class UvSmartProject:
    """uv_unwrap_pack, default impl: Smart UV Project (charts, flattening by
    projection and packing in one operator)."""
    impl = "bpy.ops.uv.smart_project (angle_limit 66 deg, margin_method FRACTION) in edit mode"

    def __init__(self, base, case):
        self.base = base
        op = case["op_params"]
        self.margin = float(op.get("margin", 0.001))
        self.angle_limit = float(op.get("angle_limit_deg", 66.0))
        self.area_weight = float(op.get("area_weight", 0.0))
        if type(self) is UvSmartProject:
            self.impl = ("bpy.ops.uv.smart_project (angle_limit %g deg, area_weight %g, margin_method "
                         "FRACTION) in edit mode" % (self.angle_limit, self.area_weight))

    def _filtered(self, op, **kw):
        props = op.get_rna_type().properties.keys()
        return {k: v for k, v in kw.items() if k in props}

    def _smart(self):
        bpy.ops.uv.smart_project(**self._filtered(
            bpy.ops.uv.smart_project, angle_limit=math.radians(self.angle_limit), margin_method="FRACTION",
            island_margin=self.margin, area_weight=self.area_weight, correct_aspect=True,
            scale_to_bounds=False))

    def prepare(self, i):
        self.obj = new_object("uv", self.base.copy())
        bpy.ops.object.mode_set(mode="EDIT")
        bpy.ops.mesh.select_mode(type="FACE")
        bpy.ops.mesh.select_all(action="SELECT")

    def run(self):
        self._smart()

    def dump(self, path):
        bpy.ops.object.mode_set(mode="OBJECT")
        write_meshfile(path, self.obj.data, uvs=True, positions=False)

    def finish(self):
        bpy.ops.object.mode_set(mode="OBJECT")
        c = mesh_counts(self.obj.data)
        remove_object(self.obj)
        return c, {}


class UvAngleBased(UvSmartProject):
    """uv_unwrap_pack, --impl angle_based: seams from the Smart UV Project
    islands (untimed), then Unwrap (Angle Based) + Pack Islands (timed)."""
    impl = ("bpy.ops.uv.unwrap(method='ANGLE_BASED') + bpy.ops.uv.pack_islands "
            "(seams from smart_project islands, untimed)")

    def prepare(self, i):
        super().prepare(i)
        self._smart()
        bpy.ops.uv.select_all(action="SELECT")
        bpy.ops.uv.seams_from_islands()
        bpy.ops.mesh.select_all(action="SELECT")

    def run(self):
        bpy.ops.uv.unwrap(**self._filtered(bpy.ops.uv.unwrap, method="ANGLE_BASED", fill_holes=True,
                                           correct_aspect=True, margin_method="FRACTION", margin=self.margin))
        bpy.ops.uv.select_all(action="SELECT")
        bpy.ops.uv.pack_islands(**self._filtered(bpy.ops.uv.pack_islands, rotate=True, scale=True,
                                                 margin_method="FRACTION", margin=self.margin))


class BooleanModifier(ModifierApply):
    """Boolean modifier against a second object, applied (timed). Output is
    checked by closedness and volume, not counts (see README)."""
    solver = "EXACT"

    def __init__(self, base, case):
        super().__init__(base, case)
        inp = case["input"]
        pos, sizes, corners = gen_boolean_b(inp["generator"], inp["params"])
        self.cutter = new_object("cutter", build_mesh("cutter", pos, sizes, corners))
        self.cutter.hide_render = True
        self.impl = "Boolean modifier (%s solver, %s) + bpy.ops.object.modifier_apply" % (
            self.solver, case["op_params"]["operation"])

    def setup_modifier(self, obj):
        m = obj.modifiers.new("boolean", "BOOLEAN")
        m.operation = self.case["op_params"]["operation"].upper()
        solvers = m.bl_rna.properties["solver"].enum_items.keys()
        want = self.solver
        if want == "FAST" and "FAST" not in solvers:
            want = "FLOAT"  # renamed in newer Blender versions
        m.solver = want
        m.object = self.cutter
        if hasattr(m, "use_self"):
            m.use_self = False
        if hasattr(m, "use_hole_tolerant"):
            m.use_hole_tolerant = False
        self.solver_used = want
        return m

    def finish(self):
        me = self.obj.data
        c = mesh_counts(me)
        bm = bmesh.new()
        bm.from_mesh(me)
        nonmanifold = sum(1 for e in bm.edges if not e.is_manifold)
        boundary = sum(1 for e in bm.edges if e.is_boundary)
        vol = bm.calc_volume(signed=True)
        bm.free()
        remove_object(self.obj)
        return c, {"closed": nonmanifold == 0, "nonmanifold_edges": nonmanifold,
                   "boundary_edges": boundary, "volume": vol, "solver": self.solver_used}


class BooleanFast(BooleanModifier):
    solver = "FAST"


class BooleanManifold(BooleanModifier):
    solver = "MANIFOLD"


def glb_summary(path):
    """Read the GLB JSON chunk and report vertex/index counts actually written."""
    with open(path, "rb") as f:
        magic, _version, _length = struct.unpack("<4sII", f.read(12))
        if magic != b"glTF":
            return {"glb_error": "bad magic"}
        clen, ctype = struct.unpack("<II", f.read(8))
        doc = json.loads(f.read(clen))
    acc = doc.get("accessors", [])
    verts = 0
    indices = 0
    for m in doc.get("meshes", []):
        for prim in m.get("primitives", []):
            verts += acc[prim["attributes"]["POSITION"]]["count"]
            if "indices" in prim:
                indices += acc[prim["indices"]]["count"]
    return {"glb_vertices": verts, "glb_triangles": indices // 3}


OPS = {
    "extrude_faces": {"default": ExtrudeFacesEditMode, "bmesh": ExtrudeFaces},
    "subdivide_cc": {"default": SubdivideCC},
    "mirror": {"default": Mirror},
    "bevel": {"default": Bevel},
    "merge_by_distance": {"default": MergeByDistance},
    "vertex_normals": {"default": VertexNormals},
    "gltf_export": {"default": GltfExport},
    "uv_unwrap_pack": {"default": UvSmartProject, "angle_based": UvAngleBased},
    "uv_project_pack": {"default": UvSmartProject},


    "boolean": {"default": BooleanModifier, "exact": BooleanModifier, "fast": BooleanFast,
                "manifold": BooleanManifold},
    "decimate": {"default": Decimate},
}


# --------------------------------------------------------------------------
# Driver
# --------------------------------------------------------------------------

def blender_argv_threads():
    """The -t/--threads value given to Blender itself (before '--')."""
    argv = sys.argv
    end = argv.index("--") if "--" in argv else len(argv)
    for k in range(end - 1):
        if argv[k] in ("-t", "--threads"):
            try:
                return int(argv[k + 1])
            except ValueError:
                return None
    return None


def script_args():
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    ap = argparse.ArgumentParser(prog="blender_bench.py")
    ap.add_argument("--cases", default=os.path.join(os.path.dirname(os.path.abspath(__file__)), "cases.json"))
    ap.add_argument("--case", action="append", help="case name; repeatable")
    ap.add_argument("--threads", type=int, default=None, help="must match blender -t; recorded")
    ap.add_argument("--repeat", type=int, default=None)
    ap.add_argument("--warmup", type=int, default=None)
    ap.add_argument("--impl", default="default", help="alternate Blender implementation, e.g. editmode")
    ap.add_argument("--out", default=None)
    ap.add_argument("--startup-ms", default=None, help="comma-separated wall times of 'blender -b --factory-startup --python-expr pass'")
    ap.add_argument("--list", action="store_true")
    ap.add_argument("--machine-out", default=None)
    ap.add_argument("--mesh-out", default=None, help="directory for the result meshes (bench-quality)")
    return ap.parse_args(argv)


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        h.update(f.read())
    return h.hexdigest()


def summarize(times):
    return {
        "min_ms": min(times),
        "median_ms": statistics.median(times),
        "mean_ms": statistics.fmean(times),
        "stdev_ms": statistics.stdev(times) if len(times) > 1 else 0.0,
    }


def run_case(case, threads, repeat, warmup, impl_name, mesh_out=None):
    gen = GENERATORS[case["input"]["generator"]]
    t0 = time.perf_counter()
    pos, sizes, corners = gen(**case["input"]["params"])
    base = build_mesh(case["name"] + "_input", pos, sizes, corners)
    setup_ms = (time.perf_counter() - t0) * 1000.0
    input_counts = mesh_counts(base)

    impls = OPS[case["op"]]
    if impl_name not in impls:
        raise ValueError("op %s has no impl %r (have %s)" % (case["op"], impl_name, sorted(impls)))
    op = impls[impl_name](base, case)

    times = []
    out_counts, extra = None, {}
    for i in range(warmup + repeat):
        op.prepare(i)
        gc.collect()
        gc.disable()
        t = time.perf_counter()
        op.run()
        dt = (time.perf_counter() - t) * 1000.0
        gc.enable()
        if mesh_out and i == warmup + repeat - 1 and hasattr(op, "dump"):
            os.makedirs(mesh_out, exist_ok=True)
            op.dump(os.path.join(mesh_out, case["name"] + ".mfbq"))
        out_counts, extra = op.finish()
        if i >= warmup:
            times.append(dt)
    if hasattr(op, "close"):
        op.close()

    res = {
        "name": case["name"],
        "op": case["op"],
        "status": "ok",
        "impl": op.impl,
        "impl_variant": impl_name,
        "threads": threads,
        "warmup": warmup,
        "repeat": repeat,
        "setup_ms": setup_ms,
        "input_counts": input_counts,
        "output_counts": out_counts,
        "times_ms": times,
    }
    res.update(summarize(times))
    if case.get("count_tolerance"):
        res["count_tolerance"] = case["count_tolerance"]
    exp = case.get("expect")
    if exp and "volume" in (extra or {}):
        # Boolean cases: closed output, volume within tolerance if pinned.
        ok = extra.get("closed") == exp.get("closed", extra.get("closed"))
        if exp.get("volume") is not None:
            ok = ok and abs(extra["volume"] - exp["volume"]) <= exp.get("volume_rel_tol", 1e-3) * abs(exp["volume"])
        res["expect_match"] = ok
    elif exp:
        res["expect_match"] = all(out_counts.get(k) == v for k, v in exp.items())
    if extra:
        res["extra"] = extra
    return res


def machine_info():
    info = {
        "hostname": socket.gethostname(),
        "os": platform.system(),
        "kernel": platform.release(),
        "machine": platform.machine(),
        "logical_cpus": os.cpu_count(),
        "blender_version": bpy.app.version_string,
        "blender_build_hash": bpy.app.build_hash.decode() if isinstance(bpy.app.build_hash, bytes) else str(bpy.app.build_hash),
        "python": platform.python_version(),
    }
    sysname = platform.system()
    try:
        if sysname == "Linux":
            model, phys = None, set()
            with open("/proc/cpuinfo") as f:
                cur = {}
                for line in f:
                    if ":" in line:
                        k, v = [x.strip() for x in line.split(":", 1)]
                        cur[k] = v
                        if k == "model name" and model is None:
                            model = v
                    elif cur:
                        phys.add((cur.get("physical id"), cur.get("core id")))
                        cur = {}
                if cur:
                    phys.add((cur.get("physical id"), cur.get("core id")))
            info["cpu_model"] = model
            info["physical_cores"] = len(phys) if phys and None not in next(iter(phys)) else None
            with open("/proc/meminfo") as f:
                for line in f:
                    if line.startswith("MemTotal:"):
                        info["ram_bytes"] = int(line.split()[1]) * 1024
            info["os_release"] = platform.freedesktop_os_release().get("PRETTY_NAME")
        elif sysname == "Darwin":
            def sysctl(k):
                return subprocess.run(["sysctl", "-n", k], capture_output=True, text=True).stdout.strip()
            info["cpu_model"] = sysctl("machdep.cpu.brand_string")
            info["physical_cores"] = int(sysctl("hw.physicalcpu"))
            info["performance_cores"] = int(sysctl("hw.perflevel0.physicalcpu") or 0) or None
            info["ram_bytes"] = int(sysctl("hw.memsize"))
            info["os_release"] = "macOS " + platform.mac_ver()[0]
    except Exception as e:  # machine info is best effort
        info["machine_info_error"] = repr(e)
    return info


def merge_out(path, header, case_result):
    doc = None
    if os.path.exists(path):
        try:
            with open(path) as f:
                doc = json.load(f)
            if doc.get("schema") != SCHEMA:
                doc = None
        except (OSError, ValueError):
            doc = None
    if doc is None:
        doc = dict(header)
        doc["cases"] = []
    else:
        for k, v in header.items():
            if k not in ("startup_ms",) or v is not None:
                doc[k] = v
    doc["cases"] = [c for c in doc["cases"] if c.get("name") != case_result["name"]] + [case_result]
    tmp = path + ".tmp"
    with open(tmp, "w") as f:
        json.dump(doc, f, indent=2)
    os.replace(tmp, path)


def main():
    args = script_args()

    if args.machine_out:
        with open(args.machine_out, "w") as f:
            json.dump(machine_info(), f, indent=2)
        print("wrote", args.machine_out)
        return 0

    with open(args.cases) as f:
        spec = json.load(f)
    active = [c for c in spec["cases"] if c.get("status", "active") != "planned"]

    if args.list:
        for c in active:
            print("CASE", c["name"])
        return 0

    names = args.case or [c["name"] for c in active]
    by_name = {c["name"]: c for c in spec["cases"]}
    argv_threads = blender_argv_threads()
    threads = args.threads if args.threads is not None else argv_threads
    if args.threads is not None and argv_threads != args.threads:
        print("WARNING: --threads %s but blender was started with -t %s" % (args.threads, argv_threads), file=sys.stderr)
    repeat = args.repeat if args.repeat is not None else spec["defaults"]["repeat"]
    warmup = args.warmup if args.warmup is not None else spec["defaults"]["warmup"]

    startup = None
    if args.startup_ms:
        samples = [float(x) for x in args.startup_ms.split(",") if x.strip()]
        if samples:
            startup = {"samples_ms": samples, "min_ms": min(samples), "median_ms": statistics.median(samples)}

    header = {
        "schema": SCHEMA,
        "tool": "blender",
        "tool_version": bpy.app.version_string,
        "node": socket.gethostname().split(".")[0],  # short hostname, same as `hostname -s`
        "threads": threads,
        "blender_argv_threads": argv_threads,
        "render_threads": bpy.context.scene.render.threads,
        "cases_sha256": sha256_file(args.cases),
        "timestamp": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
        "startup_ms": startup,
    }

    rc = 0
    for name in names:
        case = by_name.get(name)
        if case is None:
            print("unknown case %r" % name, file=sys.stderr)
            return 2
        if case.get("status") == "planned":
            print("SKIP %s (planned)" % name)
            continue
        bpy.ops.wm.read_factory_settings(use_empty=True)
        try:
            res = run_case(case, threads, repeat, warmup, args.impl, args.mesh_out)
        except Exception as e:
            import traceback
            traceback.print_exc()
            res = {"name": name, "op": case["op"], "status": "error", "error": repr(e), "threads": threads}
            rc = 1
        if res["status"] == "ok":
            print("RESULT %-26s min %10.3f ms  median %10.3f ms  mean %10.3f ms  out %s%s" % (
                name, res["min_ms"], res["median_ms"], res["mean_ms"], res["output_counts"],
                "" if res.get("expect_match", True) else "  (DIFFERS FROM cases.json expect)"))
        if args.out:
            merge_out(args.out, header, res)
    return rc


if __name__ == "__main__":
    code = main()
    sys.stdout.flush()
    # Blender keeps running after --python unless told to quit; exit with our code.
    os._exit(code)
