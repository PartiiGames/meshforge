# SPDX-License-Identifier: MIT OR Apache-2.0
#
# meshforge vs Blender: weight editing rows (rig-weights track): Normalize
# All, Limit Total, Clean and Smooth on vertex groups. Imported by
# blender_bench.py, which merges OPS and GENERATORS into its own tables.
#
# Input: `weights_body_<tier>.mfw`, written once per run by
# `meshforge-bench --write-inputs` into $MESHFORGE_BENCH_INPUTS, or made on
# demand by `meshforge-bench --ensure-inputs` (blender_bench.bench_inputs_dir; format in
# crates/meshforge-bench/src/rig_weights.rs): the CC0 MakeHuman body with
# its base layer (shorts and top) as one mesh, auto-weighted, every weight
# scaled by a fixed factor so the sums are off 1. Numbers only: never
# rendered.
#
# Clean-room note: our own code; it drives Blender only through its public
# Python API (bpy), with operator names and parameters taken from the
# Blender manual and Python API reference. No Blender source code was read
# or copied.

import os
import struct

import bpy
import numpy as np

import __main__ as bb  # blender_bench.py, run as the script


def _input_path(params):
    return bb.bench_input_file("weights_body_%s_s%d.mfw" % (params.get("tier", "full"), int(params.get("subdivide", 0))))


def read_input(params):
    """(positions, face sizes, corners, joint names, rows); rows[v] is a
    list of (joint, weight)."""
    with open(_input_path(params), "rb") as f:
        b = f.read()
    if b[:4] != b"MFWT":
        raise RuntimeError("not a weights input")
    _ver, nv, nf, nc, nj = struct.unpack_from("<5I", b, 4)
    at = 24
    pos = np.frombuffer(b, dtype="<f4", count=3 * nv, offset=at).reshape(-1, 3).astype(np.float64)
    at += 12 * nv
    sizes = np.frombuffer(b, dtype="<u4", count=nf, offset=at).astype(np.int64)
    at += 4 * nf
    corners = np.frombuffer(b, dtype="<u4", count=nc, offset=at).astype(np.int64)
    at += 4 * nc
    names = []
    for _ in range(nj):
        (n,) = struct.unpack_from("<I", b, at)
        at += 4
        names.append(b[at:at + n].decode("utf-8"))
        at += n
    rows = []
    for _ in range(nv):
        n = b[at]
        at += 1
        r = []
        for _ in range(n):
            j, w = struct.unpack_from("<Hf", b, at)
            at += 6
            r.append((j, w))
        rows.append(r)
    return pos, sizes, corners, names, rows


def gen_weights_body(tier="full", subdivide=0):
    pos, sizes, corners, _, _ = read_input({"tier": tier, "subdivide": subdivide})
    return pos, sizes, corners


GENERATORS = {"weights_body": gen_weights_body}


class _WeightsOp:
    """Untimed setup (once): a template object with one vertex group per
    joint (joint order) and the input's weights. Per repeat (untimed): a
    fresh object on a copy of the template mesh, active and selected, in
    object mode. Timed: the operator on every vertex and every group."""

    impl = None

    def __init__(self, base, case):
        self.case = case
        self.p = case.get("op_params", {})
        _, _, _, names, rows = read_input(case["input"]["params"])
        if len(rows) != len(base.vertices):
            raise RuntimeError("weights input has %d rows, mesh %d vertices" % (len(rows), len(base.vertices)))
        self.template = bpy.data.objects.new(case["name"] + "_template", base.copy())
        groups = [self.template.vertex_groups.new(name=n) for n in names]
        for v, r in enumerate(rows):
            for j, w in r:
                groups[j].add([v], w, "REPLACE")
        self.nj = len(names)

    def prepare(self, i):
        self.obj = bb.new_object(self.case["name"], self.template.data.copy())
        if len(self.obj.vertex_groups) != self.nj:
            # Group names live on the object in older Blenders: copy them.
            for g in self.template.vertex_groups:
                if g.name not in self.obj.vertex_groups:
                    self.obj.vertex_groups.new(name=g.name)
        if len(self.obj.vertex_groups) != self.nj:
            raise RuntimeError("vertex groups did not copy")

    def run(self):
        r = self.call()
        if "FINISHED" not in r:
            raise RuntimeError("%s returned %r" % (self.impl, r))

    def dump(self, path):
        # `<name>.weights.bin` beside the .mfbq: MFWW, vertex count, then
        # per vertex (count u8, (joint u16, weight f32) ascending).
        me = self.obj.data
        out = bytearray(b"MFWW")
        out += struct.pack("<I", len(me.vertices))
        for v in me.vertices:
            r = sorted((g.group, g.weight) for g in v.groups)
            out += struct.pack("<B", len(r))
            for j, w in r:
                out += struct.pack("<Hf", j, w)
        with open(path[: -len(".mfbq")] + ".weights.bin", "wb") as f:
            f.write(bytes(out))
        bb.write_meshfile(path, me)

    def finish(self):
        c = bb.mesh_counts(self.obj.data)
        bb.remove_object(self.obj)
        return c, {}

    def close(self):
        me = self.template.data
        bpy.data.objects.remove(self.template, do_unlink=True)
        if me.users == 0:
            bpy.data.meshes.remove(me)


class Normalize(_WeightsOp):
    impl = "bpy.ops.object.vertex_group_normalize_all (group_select_mode ALL, lock_active off)"

    def call(self):
        return bpy.ops.object.vertex_group_normalize_all(group_select_mode="ALL", lock_active=False)


class Limit(_WeightsOp):
    impl = "bpy.ops.object.vertex_group_limit_total (group_select_mode ALL)"

    def call(self):
        return bpy.ops.object.vertex_group_limit_total(group_select_mode="ALL", limit=int(self.p.get("limit", 4)))


class Clean(_WeightsOp):
    impl = "bpy.ops.object.vertex_group_clean (group_select_mode ALL)"

    def call(self):
        return bpy.ops.object.vertex_group_clean(group_select_mode="ALL",
                                                 limit=float(self.p.get("threshold", 0.0)),
                                                 keep_single=bool(self.p.get("keep_single", False)))


class Smooth(_WeightsOp):
    """vertex_group_smooth acts on selected vertices and needs edit or
    weight-paint mode: edit mode, every vertex selected (untimed)."""

    impl = "bpy.ops.object.vertex_group_smooth (edit mode, all selected, group_select_mode ALL, expand 0)"

    def prepare(self, i):
        super().prepare(i)
        bpy.ops.object.mode_set(mode="EDIT")
        bpy.ops.mesh.select_mode(type="VERT")
        bpy.ops.mesh.select_all(action="SELECT")

    def dump(self, path):
        bpy.ops.object.mode_set(mode="OBJECT")
        super().dump(path)

    def finish(self):
        if self.obj.mode != "OBJECT":
            bpy.ops.object.mode_set(mode="OBJECT")
        return super().finish()

    def call(self):
        return bpy.ops.object.vertex_group_smooth(group_select_mode="ALL",
                                                  factor=float(self.p.get("factor", 0.5)),
                                                  repeat=int(self.p.get("repeat", 1)),
                                                  expand=0.0)


class Adjust(_WeightsOp):
    """Levels (offset, gain) or, with steps, Quantize."""

    impl = "bpy.ops.object.vertex_group_levels or vertex_group_quantize (group_select_mode ALL)"

    def call(self):
        if "steps" in self.p:
            return bpy.ops.object.vertex_group_quantize(group_select_mode="ALL", steps=int(self.p["steps"]))
        return bpy.ops.object.vertex_group_levels(group_select_mode="ALL",
                                                  offset=float(self.p.get("offset", 0.0)),
                                                  gain=float(self.p.get("gain", 1.0)))


OPS = {
    "weights_adjust": {"default": Adjust},
    "weights_normalize": {"default": Normalize},
    "weights_limit": {"default": Limit},
    "weights_clean": {"default": Clean},
    "weights_smooth": {"default": Smooth},
}
