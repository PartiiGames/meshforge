# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Blender's side of `cloth-garment` (crates/meshforge-bench/src/bin/
# cloth-garment.rs; README "Garments on bodies"): a garment on a body that
# deforms, from the scene files `cloth-garment scenes <dir>` writes.
#
#   blender -b --factory-startup --threads 4 --python cloth_garment.py -- <dir> <side> <collision_quality> [scene]
#
# For each scene: the body is a mesh at its frame-0 pose with one absolute
# shape key per frame whose pose differs from the one before (keyed 1 at
# its frame, 0 at the frames either side, linear), so the surface goes
# linearly from pose to pose within a frame, as ours does; a Collision
# modifier (outer thickness from the scene, 1 mm: Blender's minimum). The
# garment is Blender's default cloth (quality 5, the scene's vertex mass,
# collision distance = our thickness), its pins in a pin group; the pinned
# part of the body does not move. Self-collision off on both sides.
# Writes <dir>/<scene>/<side>/frames.bin (world positions of every frame,
# frame 1 = the start, float32 little endian) and result.json (frame_set
# wall time, peak resident set of the process before and after).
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
only = args[3] if len(args) > 3 else None
SCENES = [only] if only else [n for n in ("dog_coat", "hlab_skirt") if os.path.exists(os.path.join(root, n, "scene.json"))]


def peak_rss_mib():
    with open("/proc/self/status") as fh:
        for line in fh:
            if line.startswith("VmHWM:"):
                return int(line.split()[1]) / 1024.0
    return None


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
    d0 = os.path.join(root, name)
    s = json.load(open(os.path.join(d0, "scene.json")))
    sc = bpy.context.scene
    frames = int(s["frames"])
    sc.render.fps = int(round(s["fps"]))
    sc.render.fps_base = 1.0
    sc.frame_start = 1
    sc.frame_end = frames + 1
    sc.use_gravity = True
    sc.gravity = s["gravity"]

    nc = int(s["collider"]["verts"])
    col = np.fromfile(os.path.join(d0, "collider.bin"), dtype="<f4").reshape(frames + 1, nc, 3)
    body = mesh("body", col[0], s["collider"]["faces"])
    body.shape_key_add(name="Basis", from_mix=False)
    keyed = 0
    for f in range(1, frames + 1):
        if np.array_equal(col[f], col[0]):
            # Back at the basis: nothing to key at this frame.
            continue
        k = body.shape_key_add(name="pose_%d" % f, from_mix=False)
        k.data.foreach_set("co", col[f].astype(np.float32).ravel())
        k.slider_min = 0.0
        k.value = 0.0
        k.keyframe_insert("value", frame=f)       # pose f-1 (Blender frame f)
        k.value = 1.0
        k.keyframe_insert("value", frame=f + 1)   # pose f
        k.value = 0.0
        k.keyframe_insert("value", frame=f + 2)
        keyed += 1
    body.modifiers.new("Collision", "COLLISION")
    body.collision.thickness_outer = float(s["blender"]["collider_thickness_outer"])
    sc.frame_set(1)

    cloth = mesh("cloth", s["cloth"]["verts"], s["cloth"]["faces"])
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
    # The body's evaluated pose at each frame must be the scene's (checks the keys).
    rss0 = peak_rss_mib()
    out = [world_positions(cloth)]
    frame_ms = []
    for f in range(2, frames + 2):
        t = time.perf_counter()
        sc.frame_set(f)
        frame_ms.append((time.perf_counter() - t) * 1000.0)
        out.append(world_positions(cloth))
    rss = peak_rss_mib()
    # Untimed: the body as Blender evaluated it, against the scene's poses.
    pose_err = 0.0
    for f in range(1, frames + 2):
        sc.frame_set(f)
        pose_err = max(pose_err, float(np.abs(world_positions(body) - col[f - 1]).max()))
    d = os.path.join(d0, side)
    os.makedirs(d, exist_ok=True)
    np.concatenate([o.ravel() for o in out]).astype("<f4").tofile(os.path.join(d, "frames.bin"))
    with open(os.path.join(d, "result.json"), "w") as fh:
        json.dump({
            "impl": "Blender %s Cloth modifier (quality %d, collision quality %d, vertex mass %g kg, distance_min %g m) + Collision modifier (thickness_outer %g m) on a shape-keyed body (%d keys)" % (
                bpy.app.version_string, st.quality, cq, st.mass, cs.distance_min, body.collision.thickness_outer, keyed),
            "frames_ms": sum(frame_ms),
            "frame_ms": frame_ms,
            "threads": sc.render.threads,
            "rss_before_mib": rss0,
            "peak_rss_mib": rss,
            "collider_pose_max_error_m": pose_err,
        }, fh, indent=1)
    print("%s: %s %.1f ms (%d frames), peak RSS %.1f MiB, body pose error %.2e m" % (name, side, sum(frame_ms), frames, rss, pose_err))
    if pose_err > 1e-5:
        print("FAILED: body pose differs from the scene by %g m" % pose_err)
        sys.stdout.flush()
        os._exit(1)
sys.stdout.flush()
os._exit(0)
