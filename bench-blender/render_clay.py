# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Clay render of one cube corner of the `bevel` case: Blender's result (left)
# and meshforge's (right), side by side, with the edges drawn as thin dark
# wires so the corner patches show. Headless (blender -b), Cycles on the CPU.
#
#   blender -b --factory-startup --python render_clay.py -- \
#     --blender-mesh meshes/blender/bevel.mfbq --meshforge-mesh meshes/meshforge/bevel.mfbq \
#     --out bevel.png [--size 480] [--samples 32]
#
# Clean-room note: our own code; Blender is driven only through its public
# Python API. Synthetic input only (a cube).

import argparse
import os
import struct
import sys
import tempfile

import bpy
import numpy as np
from mathutils import Vector


def read_mfbq(path):
    with open(path, "rb") as f:
        data = f.read()
    if data[:4] != b"MFBQ":
        raise ValueError("%s: not an .mfbq file" % path)
    _ver, nv, nf, nc, _flags = struct.unpack("<5I", data[4:24])
    o = 24
    pos = np.frombuffer(data, "<f4", nv * 3, o).reshape(-1, 3)
    o += nv * 12
    sizes = np.frombuffer(data, "<u4", nf, o)
    o += nf * 4
    corners = np.frombuffer(data, "<u4", nc, o)
    return pos, sizes, corners


def build(name, path):
    pos, sizes, corners = read_mfbq(path)
    me = bpy.data.meshes.new(name)
    me.vertices.add(len(pos))
    me.vertices.foreach_set("co", pos.astype(np.float32).ravel())
    me.loops.add(len(corners))
    me.loops.foreach_set("vertex_index", corners.astype(np.int32))
    me.polygons.add(len(sizes))
    starts = np.zeros(len(sizes), dtype=np.int32)
    starts[1:] = np.cumsum(sizes)[:-1]
    me.polygons.foreach_set("loop_start", starts)
    me.update(calc_edges=True)
    obj = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(obj)
    return obj


def material(name, rgb, rough):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    bsdf = m.node_tree.nodes.get("Principled BSDF")
    bsdf.inputs["Base Color"].default_value = (*rgb, 1.0)
    bsdf.inputs["Roughness"].default_value = rough
    return m


def main():
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    ap = argparse.ArgumentParser(prog="render_clay.py")
    ap.add_argument("--blender-mesh", required=True)
    ap.add_argument("--meshforge-mesh", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--size", type=int, default=480)
    ap.add_argument("--samples", type=int, default=32)
    ap.add_argument("--corner", default="1,1,1", help="point to look at")
    ap.add_argument("--view-scale", type=float, default=0.16, help="orthographic width")
    a = ap.parse_args(argv)

    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    scene.render.engine = "CYCLES"
    scene.cycles.device = "CPU"
    scene.cycles.samples = a.samples
    scene.cycles.use_denoising = False
    scene.render.resolution_x = a.size
    scene.render.resolution_y = a.size
    scene.render.film_transparent = False
    scene.render.image_settings.file_format = "PNG"
    scene.view_settings.view_transform = "Standard"
    world = bpy.data.worlds.new("w")
    world.use_nodes = True
    world.node_tree.nodes["Background"].inputs["Color"].default_value = (0.45, 0.47, 0.5, 1)
    world.node_tree.nodes["Background"].inputs["Strength"].default_value = 0.6
    scene.world = world

    clay = material("clay", (0.78, 0.74, 0.68), 0.55)
    wire = material("wire", (0.05, 0.05, 0.06), 0.9)
    objs = []
    for name, path in (("blender", a.blender_mesh), ("meshforge", a.meshforge_mesh)):
        o = build(name, path)
        o.data.materials.append(clay)
        for p in o.data.polygons:
            p.use_smooth = False
        w = bpy.data.objects.new(name + "_wire", o.data.copy())
        scene.collection.objects.link(w)
        mod = w.modifiers.new("wire", "WIREFRAME")
        mod.thickness = a.view_scale * 0.004
        mod.use_replace = True
        w.data.materials.clear()
        w.data.materials.append(wire)
        objs.append((o, w))

    target = Vector([float(x) for x in a.corner.split(",")])
    d = Vector((1.0, 0.75, 0.55)).normalized()
    cam_data = bpy.data.cameras.new("cam")
    cam_data.type = "ORTHO"
    cam_data.ortho_scale = a.view_scale
    cam = bpy.data.objects.new("cam", cam_data)
    scene.collection.objects.link(cam)
    cam.location = target + d * 3.0
    cam.rotation_euler = (-d).to_track_quat("-Z", "Y").to_euler()
    scene.camera = cam
    sun_data = bpy.data.lights.new("sun", "SUN")
    sun_data.energy = 3.0
    sun = bpy.data.objects.new("sun", sun_data)
    scene.collection.objects.link(sun)
    sun.rotation_euler = Vector((0.6, 1.0, 0.8)).normalized().to_track_quat("Z", "Y").to_euler()

    tmp = tempfile.mkdtemp(prefix="meshforge-clay-")
    frames = []
    for k, (o, w) in enumerate(objs):
        for j, (o2, w2) in enumerate(objs):
            hide = j != k
            o2.hide_render = hide
            w2.hide_render = hide
        path = os.path.join(tmp, "%d.png" % k)
        scene.render.filepath = path
        bpy.ops.render.render(write_still=True)
        img = bpy.data.images.load(path)
        px = np.empty(img.size[0] * img.size[1] * 4, dtype=np.float32)
        img.pixels.foreach_get(px)
        frames.append(px.reshape(img.size[1], img.size[0], 4))
        bpy.data.images.remove(img)
        os.remove(path)
    os.rmdir(tmp)
    gap = np.ones((a.size, 8, 4), dtype=np.float32)
    both = np.concatenate([frames[0], gap, frames[1]], axis=1)
    out = bpy.data.images.new("side_by_side", both.shape[1], both.shape[0], alpha=True)
    out.pixels.foreach_set(both.ravel())
    out.filepath_raw = os.path.abspath(a.out)
    out.file_format = "PNG"
    out.save()
    print("wrote %s (left: Blender, right: meshforge)" % a.out)


if __name__ == "__main__":
    main()
    sys.stdout.flush()
    os._exit(0)
