# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Free-fall test of Blender's cloth air damping (black box, public Python
# API only), for bench-blender/README.md "Cloth air drag". A square patch
# (side a, edge h) of default cloth, no collider, no pins, falls under
# gravity -Z for `frames` frames at 24 fps; per run, one JSON line with the
# patch centroid's drop at every frame. friction_fit.py's sibling
# airdrag_fit.py fits dv/dt = A - c·v to it.
#   blender -b --factory-startup --python airdrag.py -- \
#       air(comma) mass(comma) [q=5] [frames=96] [a=0.1] [h=0.01] [tilt=0] out=path.jsonl
# tilt: the patch's angle from horizontal in degrees (90: edge-on fall).
# Clean-room note: our own code; Blender is driven only through its public
# Python API.
import json, math, os, sys
import bpy
import numpy as np

args = sys.argv[sys.argv.index("--") + 1:]
airs = [float(x) for x in args[0].split(",")]
masses = [float(x) for x in args[1].split(",")]
kw = dict(a.split("=", 1) for a in args[2:])
q = int(kw.get("q", 5))
frames = int(kw.get("frames", 96))
side = float(kw.get("a", 0.1))
h = float(kw.get("h", 0.01))
tilt = math.radians(float(kw.get("tilt", 0)))
out = open(kw["out"], "a")
FPS = 24.0

bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.fps = int(FPS); sc.render.fps_base = 1.0
sc.frame_start = 1; sc.frame_end = frames + 1
sc.use_gravity = True; sc.gravity = (0.0, 0.0, -9.81)
n = int(round(side / h))
U = np.array([1.0, 0.0, 0.0]); V = np.array([0.0, math.cos(tilt), math.sin(tilt)])
verts = [tuple((-side / 2 + i * h) * U + (-side / 2 + j * h) * V) for j in range(n + 1) for i in range(n + 1)]
faces = [(j * (n + 1) + i, j * (n + 1) + i + 1, (j + 1) * (n + 1) + i + 1, (j + 1) * (n + 1) + i)
         for j in range(n) for i in range(n)]
for air in airs:
    for m in masses:
        me = bpy.data.meshes.new("p"); me.from_pydata(verts, [], faces); me.update()
        ob = bpy.data.objects.new("p", me); sc.collection.objects.link(ob)
        mod = ob.modifiers.new("Cloth", "CLOTH"); st = mod.settings
        st.quality = q; st.mass = m; st.air_damping = air; st.time_scale = 1.0
        mod.collision_settings.use_collision = False
        mod.point_cache.frame_start = 1; mod.point_cache.frame_end = frames + 1
        drop = []
        for f in range(1, frames + 2):
            sc.frame_set(f)
            dg = bpy.context.evaluated_depsgraph_get(); e = ob.evaluated_get(dg); mm = e.to_mesh()
            co = np.empty(len(mm.vertices) * 3, dtype=np.float32); mm.vertices.foreach_get("co", co)
            e.to_mesh_clear()
            drop.append(-float(co.reshape(-1, 3)[:, 2].mean()))
        bpy.data.objects.remove(ob, do_unlink=True); bpy.data.meshes.remove(me)
        drop = [x - drop[0] for x in drop]
        out.write(json.dumps({"side": "blender", "air": air, "m": m, "q": q, "h": h, "a": side,
                              "tilt": math.degrees(tilt), "fps": FPS, "s": [round(x, 6) for x in drop]}) + "\n")
        out.flush()
        print("DRAG air %g m %g q %d h %g tilt %.0f speed over last second %.4f" % (
            air, m, q, h, math.degrees(tilt), drop[frames] - drop[frames - 24]))
        sys.stdout.flush()
sys.stdout.flush(); os._exit(0)
