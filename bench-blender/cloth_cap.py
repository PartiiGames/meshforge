# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Blender's side of the `cloth_cap` example (crates/meshforge/examples/
# cloth_cap.rs): the same six-panel crown on the same head form, its front
# band pinned to the rigid bill, from the scene.json the example wrote.
#
#   blender -b --factory-startup -t 4 --python-exit-code 1 --python cloth_cap.py -- <scene-dir> <out-dir> [structured 0|1] [quality]
#
# Rigid-bill pin, as a black box: head, bill (a Collision object, the same
# collision shape as ours) and cloth are parented to an empty at the neck
# (0, 0, -0.1) keyed from the scene's per-frame poses (yaw about Z, then nod
# about Y: rotation mode ZYX); the band's pinned vertices are in the pin
# group, so they follow the empty (and so the bill) rigidly, like our
# vertices bound to the bill. Material: the benchmark's conversion of ours
# (bench-blender/README.md "Cloth presets": bend 1.22e-8 ~ Blender 0.5,
# roughly linear; shear 86.9 ~ 15; vertex mass = density / 0.5): bending 4
# (1e-7), tension 15, shear 15, mass 0.5; structured: the front panels'
# vertex group drives bending up to 1200 (3e-5) and tension and shear up to
# 750 (50x). Writes <out>/frames.bin (world positions, frame 1 = the start)
# and result.json (frame_set wall time, peak RSS).
#
# Clean-room note: our own code; Blender is driven only through its public
# Python API.
import json, math, os, resource, sys, time
import bpy
import numpy as np

a = sys.argv[sys.argv.index("--") + 1:]
src, out = a[0], a[1]
structured = len(a) > 2 and a[2] == "1"
quality = int(a[3]) if len(a) > 3 else 5

def mesh(name, verts, faces, parent=None):
    me = bpy.data.meshes.new(name)
    me.from_pydata([tuple(v) for v in verts], [], [tuple(f) for f in faces])
    me.update(calc_edges=True)
    ob = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(ob)
    if parent is not None:
        ob.parent = parent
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
sc.use_gravity = True; sc.gravity = (0.0, 0.0, -9.81)

neck = bpy.data.objects.new("neck", None); sc.collection.objects.link(neck)
neck.location = (0.0, 0.0, -0.1); neck.rotation_mode = "ZYX"
for f, (yaw, nod) in enumerate(s["poses"]):
    neck.rotation_euler = (0.0, nod, yaw)
    neck.keyframe_insert("rotation_euler", frame=f + 1)
sc.frame_set(1)

def local(vs):
    return [(v[0] - 0.0, v[1] - 0.0, v[2] + 0.1) for v in vs]

hv = np.fromfile(os.path.join(src, "head.bin"), dtype="<f4").reshape(-1, s["head"]["nverts"], 3)[0]
head = mesh("head", local(hv), s["head"]["faces"], neck)
head.modifiers.new("Collision", "COLLISION"); head.collision.thickness_outer = 0.001
bill = mesh("bill", local(s["bill_collide"]["verts"]), s["bill_collide"]["faces"], neck)
bill.modifiers.new("Collision", "COLLISION"); bill.collision.thickness_outer = 0.001

cv = s["cloth"]["verts"]
cloth = mesh("cap", local(cv), s["cloth"]["faces"], neck)
pin = cloth.vertex_groups.new(name="pin")
pin.add([int(p) for p in s["band_front"]], 1.0, "REPLACE")
mod = cloth.modifiers.new("Cloth", "CLOTH")
st = mod.settings
st.quality = quality; st.mass = 0.5; st.time_scale = 1.0
st.tension_stiffness = 15; st.compression_stiffness = 15; st.shear_stiffness = 15; st.bending_stiffness = 4
st.vertex_group_mass = "pin"
if structured:
    fr = cloth.vertex_groups.new(name="front")
    # The crown's top vertex (on the axis) is in no panel, as in cloth_cap.rs.
    front = [i for i, v in enumerate(cv) if math.hypot(v[0], v[1]) > 1e-6 and abs(math.atan2(v[1], v[0])) <= math.pi / 3 + 1e-4]
    fr.add(front, 1.0, "REPLACE")
    st.vertex_group_bending = "front"; st.bending_stiffness_max = 1200
    st.vertex_group_structural_stiffness = "front"; st.tension_stiffness_max = 750; st.compression_stiffness_max = 750
    st.vertex_group_shear_stiffness = "front"; st.shear_stiffness_max = 750
cs = mod.collision_settings
cs.use_collision = True; cs.collision_quality = 2
cs.distance_min = 0.005; cs.use_self_collision = False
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
json.dump({"impl": "Blender %s cloth (quality %d, structured %s), pins via parenting to the posed neck empty" % (bpy.app.version_string, quality, structured),
    "frames_ms": sum(ms), "frame_ms": ms, "threads": sc.render.threads, "rss_before_kb": rss0, "peak_rss_kb": rss1},
    open(os.path.join(out, "result.json"), "w"), indent=1)
print("BLENDERCAP structured %s quality %d: %.0f ms, rss %d -> %d kB" % (structured, quality, sum(ms), rss0, rss1))
sys.stdout.flush()
os._exit(0)
