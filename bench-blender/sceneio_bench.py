# SPDX-License-Identifier: MIT OR Apache-2.0
#
# meshforge vs Blender: scatter, scene hierarchy and the OBJ / PLY files
# (scene-io track). Imported by blender_bench.py, which merges OPS into its
# own table.
#
# Clean-room note: our own code; it drives Blender only through its public
# Python API (bpy), with operator, node and property names taken from the
# Blender manual and Python API reference. No Blender source code was read
# or copied.

import hashlib
import os
import tempfile

import bpy
import numpy as np
from mathutils import Vector

import __main__ as bb  # blender_bench.py, run as the script


def _known(op, wanted):
    props = op.get_rna_type().properties.keys()
    return {k: v for k, v in wanted.items() if k in props}


def _small(spec):
    pos, sizes, corners = bb.GENERATORS[spec["generator"]](**spec.get("params", {}))
    return bb.build_mesh("instance", pos, sizes, corners)


# --------------------------------------------------------------------------
# Scatter: Distribute Points on Faces + Instance on Points (+ Realize)
# --------------------------------------------------------------------------

def _group(p, inst):
    """Geometry nodes: points on the surface, copies aligned to the normal,
    turned at random about it and scaled at random."""
    ng = bpy.data.node_groups.new("scatter", "GeometryNodeTree")
    ng.interface.new_socket("Geometry", in_out="INPUT", socket_type="NodeSocketGeometry")
    ng.interface.new_socket("Geometry", in_out="OUTPUT", socket_type="NodeSocketGeometry")
    n, link = ng.nodes, ng.links.new
    gin, gout = n.new("NodeGroupInput"), n.new("NodeGroupOutput")
    dist = n.new("GeometryNodeDistributePointsOnFaces")
    if p.get("min_distance"):
        dist.distribute_method = "POISSON"
        dist.inputs["Distance Min"].default_value = float(p["min_distance"])
        dist.inputs["Density Max"].default_value = float(p["density"])
    else:
        dist.inputs["Density"].default_value = float(p["density"])
    dist.inputs["Seed"].default_value = int(p.get("seed", 0))
    link(gin.outputs[0], dist.inputs["Mesh"])

    spin = n.new("FunctionNodeRandomValue")
    spin.data_type = "FLOAT"
    fl = [s for s in spin.inputs if s.type == "VALUE" and s.enabled]
    fl[0].default_value, fl[1].default_value = 0.0, 2.0 * np.pi
    aa = n.new("FunctionNodeAxisAngleToRotation")
    aa.inputs["Axis"].default_value = (0.0, 0.0, 1.0)
    link([s for s in spin.outputs if s.enabled][0], aa.inputs["Angle"])
    rot = n.new("FunctionNodeRotateRotation")
    rot.rotation_space = "LOCAL"
    link(dist.outputs["Rotation"], rot.inputs["Rotation"])
    link(aa.outputs["Rotation"], rot.inputs["Rotate By"])

    size = n.new("FunctionNodeRandomValue")
    size.data_type = "FLOAT"
    fl = [s for s in size.inputs if s.type == "VALUE" and s.enabled]
    fl[0].default_value, fl[1].default_value = [float(x) for x in p.get("scale", [1.0, 1.0])]

    info = n.new("GeometryNodeObjectInfo")
    info.inputs["Object"].default_value = inst
    iop = n.new("GeometryNodeInstanceOnPoints")
    link(dist.outputs["Points"], iop.inputs["Points"])
    link(info.outputs["Geometry"], iop.inputs["Instance"])
    link(rot.outputs["Rotation"], iop.inputs["Rotation"])
    link([s for s in size.outputs if s.enabled][0], iop.inputs["Scale"])
    last = iop.outputs["Instances"]
    if p.get("realize"):
        real = n.new("GeometryNodeRealizeInstances")
        link(last, real.inputs["Geometry"])
        last = real.outputs["Geometry"]
    link(last, gout.inputs[0])
    return ng


class Scatter:
    impl = ("geometry nodes on the evaluated depsgraph: Distribute Points on Faces (random or Poisson disk), "
            "aligned rotation + random spin, random scale, Instance on Points (+ Realize Instances)")

    def __init__(self, base, case):
        self.base, self.p = base, case["op_params"]
        self.inst = bb.new_object("copy", _small(self.p["instance"]))
        self.inst.hide_render = True

    def prepare(self, i):
        self.ng = _group(self.p, self.inst)
        self.obj = bb.new_object("surface", self.base.copy())
        m = self.obj.modifiers.new("scatter", "NODES")
        m.node_group = self.ng

    def run(self):
        self.dg = bpy.context.evaluated_depsgraph_get()
        self.ev = self.obj.evaluated_get(self.dg)
        self.touch = len(self.ev.data.vertices)

    def finish(self):
        x = {}
        if self.p.get("realize"):
            x["result_faces"] = len(self.ev.data.polygons)
        else:
            t = np.array([list(i.matrix_world.translation) for i in self.dg.object_instances
                          if i.is_instance and i.parent and i.parent.original == self.obj])
            x["instances"] = len(t)
            if self.p.get("min_distance") and len(t):
                from mathutils.kdtree import KDTree
                k = KDTree(len(t))
                for j, c in enumerate(t):
                    k.insert(c, j)
                k.balance()
                x["min_spacing"] = min(k.find_n(c, 2)[1][2] for c in t)
        bb.remove_object(self.obj)
        bpy.data.node_groups.remove(self.ng)
        return bb.mesh_counts(self.base), x

    def close(self):
        bb.remove_object(self.inst)


# --------------------------------------------------------------------------
# Hierarchy
# --------------------------------------------------------------------------

def _tree(p, mesh):
    """root empty -> `groups` empties -> `objects` objects, spread out."""
    link = bpy.context.scene.collection.objects.link
    made = []

    def add(name, data, parent, at):
        o = bpy.data.objects.new(name, data)
        o.parent = parent
        o.location = at
        link(o)
        made.append(o)
        return o

    root = add("root", None, None, (0.0, 0.0, 0.0))
    per = int(p["objects"]) // int(p["groups"])
    for g in range(int(p["groups"])):
        e = add("g%d" % g, None, root, (0.0, 3.0 * g, 0.0))
        for k in range(per):
            data = mesh if p.get("linked", True) else mesh.copy()
            add("o%d_%d" % (g, k), data, e, (3.0 * k, 0.0, 0.0))
    return root, made


def _drop(made, base):
    meshes = {o.data for o in made if o.data is not None and o.data is not base}
    for o in made:
        bpy.data.objects.remove(o, do_unlink=True)
    for m in meshes:
        bpy.data.meshes.remove(m)


class HierarchyMove:
    impl = "root.location / rotation_euler set, then view_layer.update() (every world matrix; vertices stay local)"

    def __init__(self, base, case):
        self.base = base
        self.root, self.made = _tree(case["op_params"], base)
        bpy.context.view_layer.update()

    def prepare(self, i):
        # Every repeat makes the same move from the same start (as ours).
        self.root.location = (0.0, 0.0, 0.0)
        self.root.rotation_euler = (0.0, 0.0, 0.0)
        bpy.context.view_layer.update()

    def run(self):
        self.root.location = (0.1, 0.0, 0.0)
        self.root.rotation_euler = (0.0, 0.0, np.radians(5.0))
        bpy.context.view_layer.update()

    def finish(self):
        o = self.made[-1]
        t = o.matrix_world.translation
        if o.data is not self.base:  # its own mesh: the mean of its vertices
            co = np.empty(len(o.data.vertices) * 3, dtype=np.float32)
            o.data.vertices.foreach_get("co", co)
            t = o.matrix_world @ Vector(co.reshape(-1, 3).astype(np.float64).mean(axis=0))
        return bb.mesh_counts(self.base), {"objects": len(self.made), "last_at": [t.x, t.y, t.z]}

    def close(self):
        _drop(self.made, self.base)


class GltfTreeExport:
    impl = "bpy.ops.export_scene.gltf (GLB) of the parented, linked objects"

    def __init__(self, base, case):
        self.base = base
        self.root, self.made = _tree(case["op_params"], base)
        self.dir = tempfile.mkdtemp(prefix="meshforge-bench-")
        self.path = os.path.join(self.dir, "out.glb")
        self.kw = _known(bpy.ops.export_scene.gltf, {
            "filepath": self.path, "export_format": "GLB", "export_normals": True, "export_texcoords": False,
            "export_materials": "NONE", "export_animations": False, "export_skins": False, "export_morph": False,
            "export_cameras": False, "export_lights": False, "export_yup": True, "export_apply": False,
            "use_selection": False})

    def prepare(self, i):
        if os.path.exists(self.path):
            os.remove(self.path)

    def run(self):
        bpy.ops.export_scene.gltf(**self.kw)

    def finish(self):
        import json
        import struct
        with open(self.path, "rb") as f:
            b = f.read()
        doc = json.loads(b[20:20 + struct.unpack("<I", b[12:16])[0]])
        return bb.mesh_counts(self.base), {
            "file_bytes": len(b), "nodes": len(doc["nodes"]), "meshes": len(doc["meshes"]),
            "roots": len(doc["scenes"][0]["nodes"])}

    def close(self):
        _drop(self.made, self.base)
        if os.path.exists(self.path):
            os.remove(self.path)
        os.rmdir(self.dir)


# --------------------------------------------------------------------------
# Files
# --------------------------------------------------------------------------

class _File:
    ext = ""

    def __init__(self, base, case):
        self.base = base
        self.dir = tempfile.mkdtemp(prefix="meshforge-bench-")
        self.path = os.path.join(self.dir, "x." + self.ext)

    def _import(self):
        """Reads the file back with Blender's own importer."""
        before = set(bpy.data.objects)
        self.reader(**_known(self.reader, {"filepath": self.path, "forward_axis": "Y", "up_axis": "Z",
                                           "global_scale": 1.0, "use_scene_unit": False}))
        new = [o for o in bpy.data.objects if o not in before]
        if len(new) != 1:
            raise RuntimeError("the import made %d objects" % len(new))
        return new[0]

    def close(self):
        if os.path.exists(self.path):
            os.remove(self.path)
        os.rmdir(self.dir)


class _Export(_File):
    def __init__(self, base, case):
        super().__init__(base, case)
        base.polygons.foreach_set("use_smooth", np.ones(len(base.polygons), dtype=bool))
        self.obj = bb.new_object("src", base)

    def prepare(self, i):
        if os.path.exists(self.path):
            os.remove(self.path)

    def run(self):
        self.writer(**self.kw)

    def dump(self, path):
        o = self._import()
        bb.write_meshfile(path, o.data)
        bb.remove_object(o)

    def finish(self):
        return bb.mesh_counts(self.base), {"file_bytes": os.path.getsize(self.path)}

    def close(self):
        bpy.data.objects.remove(self.obj, do_unlink=True)
        super().close()


class ObjExport(_Export):
    impl = "bpy.ops.wm.obj_export (polygons, smooth normals)"
    ext = "obj"

    def __init__(self, base, case):
        super().__init__(base, case)
        self.writer, self.reader = bpy.ops.wm.obj_export, bpy.ops.wm.obj_import
        self.kw = _known(self.writer, {
            "filepath": self.path, "export_selected_objects": False, "apply_modifiers": False,
            "export_animation": False, "export_uv": False, "export_normals": True, "export_colors": False,
            "export_materials": False, "export_triangulated_mesh": False, "forward_axis": "Y", "up_axis": "Z",
            "global_scale": 1.0})


class PlyExport(_Export):
    impl = "bpy.ops.wm.ply_export (binary, polygons, normals)"
    ext = "ply"

    def __init__(self, base, case):
        super().__init__(base, case)
        self.writer, self.reader = bpy.ops.wm.ply_export, bpy.ops.wm.ply_import
        self.kw = _known(self.writer, {
            "filepath": self.path, "ascii_format": False, "export_selected_objects": False,
            "apply_modifiers": False, "export_uv": False, "export_normals": True, "export_colors": "NONE",
            "export_attributes": False, "export_triangulated_mesh": False, "forward_axis": "Y", "up_axis": "Z",
            "global_scale": 1.0})


def ply_bytes(me):
    """Binary PLY of the input mesh; crates/meshforge-bench/src/sceneio.rs
    writes the same bytes (both sides record the sha256)."""
    nv, nf = len(me.vertices), len(me.polygons)
    co = np.empty(nv * 3, dtype=np.float32)
    me.vertices.foreach_get("co", co)
    sizes = np.empty(nf, dtype=np.int32)
    me.polygons.foreach_get("loop_total", sizes)
    corners = np.empty(len(me.loops), dtype=np.int32)
    me.loops.foreach_get("vertex_index", corners)
    out = [("ply\nformat binary_little_endian 1.0\nelement vertex %d\nproperty float x\nproperty float y\n"
            "property float z\nelement face %d\nproperty list uchar int vertex_indices\nend_header\n"
            % (nv, nf)).encode(), co.astype("<f4").tobytes()]
    raw, at = corners.astype("<i4").tobytes(), 0
    for n in sizes.tolist():
        out.append(bytes([n]))
        out.append(raw[at:at + 4 * n])
        at += 4 * n
    return b"".join(out)


class PlyImport(_File):
    impl = "bpy.ops.wm.ply_import (binary)"
    ext = "ply"

    def __init__(self, base, case):
        super().__init__(base, case)
        self.reader = bpy.ops.wm.ply_import
        data = ply_bytes(base)
        self.sha = hashlib.sha256(data).hexdigest()
        with open(self.path, "wb") as f:
            f.write(data)

    def prepare(self, i):
        self.new = None

    def run(self):
        self.new = self._import()

    def dump(self, path):
        bb.write_meshfile(path, self.new.data)

    def finish(self):
        c = bb.mesh_counts(self.new.data)
        bb.remove_object(self.new)
        return c, {"input_sha256": self.sha}


OPS = {
    "scatter": {"default": Scatter},
    "hierarchy_move": {"default": HierarchyMove},
    "gltf_tree_export": {"default": GltfTreeExport},
    "obj_export": {"default": ObjExport},
    "ply_export": {"default": PlyExport},
    "ply_import": {"default": PlyImport},
}
