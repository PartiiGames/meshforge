# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Peirce cantilever on Blender's default cloth (black box, public API only).
# A strip clamped at x <= 0, free overhang l along +x, gravity -Z. Prints the
# tip chord angle and the bending length c = l (cos(t/2) / (8 tan t))^(1/3).
#   blender -b --factory-startup --python cantilever.py -- h l mass quality frames
# Clean-room note: our own code; Blender is driven only through its public
# Python API. bench-blender/README.md "Cloth bending" has the results.
import math, sys
import bpy, bmesh
import numpy as np

h, l, mass, quality, frames = [float(x) for x in sys.argv[sys.argv.index("--") + 1:]]
quality, frames = int(quality), int(frames)
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.fps = 24; sc.frame_start = 1; sc.frame_end = frames + 1
nx = int(round((l + 0.02) / h)); ny = max(2, int(round(0.04 / h)))
x0 = -0.02
verts = [(x0 + i * h, -0.02 + j * h, 0.0) for j in range(ny + 1) for i in range(nx + 1)]
faces = [(j * (nx + 1) + i, j * (nx + 1) + i + 1, (j + 1) * (nx + 1) + i + 1, (j + 1) * (nx + 1) + i)
         for j in range(ny) for i in range(nx)]
me = bpy.data.meshes.new("strip"); me.from_pydata(verts, [], faces); me.update()
ob = bpy.data.objects.new("strip", me); sc.collection.objects.link(ob)
pins = [k for k, v in enumerate(verts) if v[0] <= 1e-9]
vg = ob.vertex_groups.new(name="pin"); vg.add(pins, 1.0, "REPLACE")
mod = ob.modifiers.new("Cloth", "CLOTH"); st = mod.settings
st.quality = quality; st.mass = mass; st.vertex_group_mass = "pin"
mod.collision_settings.use_collision = False
mod.point_cache.frame_start = 1; mod.point_cache.frame_end = frames + 1
tip_ids = [k for k, v in enumerate(verts) if abs(v[0] - (x0 + nx * h)) < 1e-9]
lo = x0 + nx * h  # actual overhang end
for f in range(1, frames + 2):
    sc.frame_set(f)
    if f in (frames // 4, frames // 2, 3 * frames // 4, frames + 1):
        dg = bpy.context.evaluated_depsgraph_get(); e = ob.evaluated_get(dg); m = e.to_mesh()
        co = np.array([m.vertices[k].co[:] for k in tip_ids]).mean(0)
        e.to_mesh_clear()
        th = math.atan2(-co[2], co[0])
        c = lo * (math.cos(th / 2) / (8 * math.tan(th))) ** (1 / 3) if 1e-6 < th < math.pi / 2 - 1e-6 else float("nan")
        print("CANT h %.4f l %.3f mass %.3g q %d frame %d tip %.4f %.4f theta %.1f c %.5f" % (
            h, lo, mass, quality, f, co[0], co[2], math.degrees(th), c))
sys.stdout.flush(); import os; os._exit(0)
