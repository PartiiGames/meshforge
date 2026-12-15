# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Blender's side of `cloth-hat` (crates/meshforge-bench/src/bin/cloth-hat.rs):
# the same hat on the same head form, from the scene.json our run wrote.
#
#   blender -b --factory-startup -t 4 --python cloth_hat.py -- <scene-dir> <out-dir> <bending> <quality> [tension] [shear] [vertex mass]
#
# The cloth is Blender's cloth modifier with the given bending stiffness and
# quality (steps per frame), its vertex mass the benchmark's conversion of
# our density (below), its rest shape the modelled hat. The
# head is a Collision object keyframed from the scene's `motion` (angle about
# Z + translation). Writes <out>/frames.bin (frame 1 = start, f32 LE) and
# result.json (frame_set wall time, peak RSS before and after the frames).
#
# Clean-room note: our own code; Blender is driven only through its public
# Python API.
import json, os, resource, sys, time
import bpy
import numpy as np

a = sys.argv[sys.argv.index("--") + 1:]
src, out, bending, quality = a[0], a[1], float(a[2]), int(a[3])
tension = float(a[4]) if len(a) > 4 else 80.0
shear = float(a[5]) if len(a) > 5 else 80.0
# Vertex mass (kg): default the benchmark's conversion, Blender mass = our
# density (kg/m²) / 0.5 (Blender's 0.3 kg default against our cotton's 0.15).
# The physical mass per vertex (~13 g here) makes Blender's air damping,
# which does not scale with mass, hold the hat up: it falls 1 mm in 3 s.
mass_arg = float(a[6]) if len(a) > 6 else None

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

bpy.ops.wm.read_factory_settings(use_empty=True)
bpy.context.preferences.edit.keyframe_new_interpolation_type = "LINEAR"
s = json.load(open(os.path.join(src, "scene.json")))
sc = bpy.context.scene
frames = int(s["frames"])
sc.render.fps = int(round(s["fps"])); sc.render.fps_base = 1.0
sc.frame_start = 1; sc.frame_end = frames + 1
sc.use_gravity = True; sc.gravity = s["gravity"]

body = mesh("head", s["collider"]["verts"], s["collider"]["faces"])
body.modifiers.new("Collision", "COLLISION")
body.collision.thickness_outer = 0.001
for f, (ang, tx, ty, tz) in enumerate(s["motion"]):
    body.location = (tx, ty, tz); body.rotation_euler = (0.0, 0.0, ang)
    body.keyframe_insert("location", frame=f + 1)
    body.keyframe_insert("rotation_euler", frame=f + 1)
sc.frame_set(1)

V = np.array(s["cloth"]["verts"], dtype=np.float64)
area = 0.0
for fc in s["cloth"]["faces"]:
    p = V[fc]
    for k in range(1, len(fc) - 1):
        area += 0.5 * np.linalg.norm(np.cross(p[k] - p[0], p[k + 1] - p[0]))
vmass = mass_arg if mass_arg is not None else float(s["density"]) / 0.5
cloth = mesh("hat", s["cloth"]["verts"], s["cloth"]["faces"])
mod = cloth.modifiers.new("Cloth", "CLOTH")
st = mod.settings
st.quality = quality
st.mass = vmass
st.time_scale = 1.0
st.tension_stiffness = tension; st.compression_stiffness = tension
st.shear_stiffness = shear
st.bending_stiffness = bending
cs = mod.collision_settings
cs.use_collision = True; cs.collision_quality = 2
cs.distance_min = float(s["thickness"]); cs.use_self_collision = False
mod.point_cache.frame_start = 1; mod.point_cache.frame_end = frames + 1

sc.frame_set(1)
rss0 = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
res = [world_positions(cloth)]
ms = []
for f in range(2, frames + 2):
    t = time.perf_counter(); sc.frame_set(f); ms.append((time.perf_counter() - t) * 1e3)
    res.append(world_positions(cloth))
rss1 = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
os.makedirs(out, exist_ok=True)
np.concatenate([r.ravel() for r in res]).astype("<f4").tofile(os.path.join(out, "frames.bin"))
json.dump({"impl": "Blender %s cloth (quality %d, bending %g, tension/compression %g, shear %g, vertex mass %.3g kg, collision quality 2)" % (
    bpy.app.version_string, quality, bending, tension, shear, vmass),
    "bend": bending, "quality": quality, "frames_ms": sum(ms), "frame_ms": ms, "threads": sc.render.threads,
    "rss_before_kb": rss0, "peak_rss_kb": rss1}, open(os.path.join(out, "result.json"), "w"), indent=1)
print("BLENDERHAT bending %g quality %d: %.0f ms, rss %d -> %d kB" % (bending, quality, sum(ms), rss0, rss1))
sys.stdout.flush()
os._exit(0)
