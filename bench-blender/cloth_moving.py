# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Blender's side of `cloth-moving` (crates/meshforge-bench/src/bin/
# cloth-moving.rs; README "Cloth on moving colliders"): cloth on a collider
# that moves, from the scene files `cloth-moving scenes <dir>` writes.
#
#   blender -b --factory-startup --threads 4 --python cloth_moving.py -- <dir> <side> <collision_quality>
#
# For each scene: the collider is an object keyframed every frame (rotation
# about Z and location, from the scene's `motion`) with a Collision
# modifier; the cloth is Blender's default cloth (quality 5, the scene's
# vertex mass), its pins in a pin group, and parented to the collider when
# the scene binds the pins to it (so they follow it, as ours are bound to
# its surface). Self-collision off on both sides. Writes, per scene,
# <dir>/<scene>/<side>/frames.bin (world positions of every frame, frame 1
# = the start, float32 little endian) and result.json (frame_set wall time).
#
# Clean-room note: our own code; Blender is driven only through its public
# Python API.
import json
import os
import sys
import time

import bpy
import numpy as np

args = sys.argv[sys.argv.index("--") + 1:]
root, side, cq = args[0], args[1], int(args[2])
SCENES = ("ball_curtain", "skirt_turn")


def mesh(name, verts, faces):
    me = bpy.data.meshes.new(name)
    me.from_pydata([tuple(v) for v in verts], [], [tuple(f) for f in faces])
    me.update(calc_edges=True)
    if me.validate(verbose=False):
        raise RuntimeError("mesh %s failed validation" % name)
    ob = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(ob)
    return ob


def world_positions(ob):
    dg = bpy.context.evaluated_depsgraph_get()
    e = ob.evaluated_get(dg)
    me = e.to_mesh()
    try:
        co = np.empty(len(me.vertices) * 3, dtype=np.float32)
        me.vertices.foreach_get("co", co)
        co = co.reshape(-1, 3).astype(np.float64)
        m = np.array(e.matrix_world, dtype=np.float64)
        return (co @ m[:3, :3].T + m[:3, 3]).astype(np.float32)
    finally:
        e.to_mesh_clear()


for name in SCENES:
    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.context.preferences.edit.keyframe_new_interpolation_type = "LINEAR"
    s = json.load(open(os.path.join(root, name, "scene.json")))
    sc = bpy.context.scene
    frames = int(s["frames"])
    sc.render.fps = int(round(s["fps"]))
    sc.render.fps_base = 1.0
    sc.frame_start = 1
    sc.frame_end = frames + 1
    sc.use_gravity = True
    sc.gravity = s["gravity"]

    body = mesh("body", s["collider"]["verts"], s["collider"]["faces"])
    body.modifiers.new("Collision", "COLLISION")
    body.collision.thickness_outer = 0.001
    for f, (a, tx, ty, tz) in enumerate(s["motion"]):
        body.location = (tx, ty, tz)
        body.rotation_euler = (0.0, 0.0, a)
        body.keyframe_insert("location", frame=f + 1)
        body.keyframe_insert("rotation_euler", frame=f + 1)
    sc.frame_set(1)

    cloth = mesh("cloth", s["cloth"]["verts"], s["cloth"]["faces"])
    if s["pin_to_collider"]:
        cloth.parent = body
        cloth.matrix_parent_inverse = body.matrix_world.inverted()
    vg = cloth.vertex_groups.new(name="pin")
    vg.add([int(p) for p in s["pins"]], 1.0, "REPLACE")
    mod = cloth.modifiers.new("Cloth", "CLOTH")
    st = mod.settings
    st.quality = int(s["blender"]["quality"])
    st.mass = float(s["blender"]["vertex_mass"])
    st.time_scale = 1.0
    st.vertex_group_mass = "pin"
    cs = mod.collision_settings
    cs.use_collision = True
    cs.collision_quality = cq
    cs.distance_min = float(s["thickness"])
    cs.use_self_collision = False
    mod.point_cache.frame_start = 1
    mod.point_cache.frame_end = frames + 1

    sc.frame_set(1)
    out = [world_positions(cloth)]
    frame_ms = []
    for f in range(2, frames + 2):
        t = time.perf_counter()
        sc.frame_set(f)
        frame_ms.append((time.perf_counter() - t) * 1000.0)
        out.append(world_positions(cloth))
    d = os.path.join(root, name, side)
    os.makedirs(d, exist_ok=True)
    np.concatenate([o.ravel() for o in out]).astype("<f4").tofile(os.path.join(d, "frames.bin"))
    with open(os.path.join(d, "result.json"), "w") as fh:
        json.dump({
            "impl": "Blender %s Cloth modifier (quality %d, collision quality %d, vertex mass %g kg) + Collision modifier on a keyframed object%s" % (
                bpy.app.version_string, st.quality, cq, st.mass, ", cloth parented to it" if s["pin_to_collider"] else ""),
            "frames_ms": sum(frame_ms),
            "frame_ms": frame_ms,
            "threads": sc.render.threads,
        }, fh, indent=1)
    print("%s: %s %.1f ms (%d frames)" % (name, side, sum(frame_ms), frames))
sys.stdout.flush()
os._exit(0)
