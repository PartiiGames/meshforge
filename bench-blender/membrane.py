# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Black-box membrane tests on Blender's default cloth (public Python API
# only), for bench-blender/README.md "Cloth membrane":
#   tensile: a vertical strip W x L, its top row pinned, hanging under its
#            own weight; prints the mean strain along the strip at rest.
#   shear:   a vertical panel L (along x) x H (along z), its left column
#            pinned, cantilevered in its own plane under gravity; prints the
#            free end's mean drop at rest.
#   blender -b --factory-startup --python membrane.py -- tensile|shear h a b mass frames
# (tensile: a = W, b = L; shear: a = L, b = H.)
# Clean-room note: our own code; Blender is driven only through its public
# Python API.
import math, os, sys
import bpy
import numpy as np

kind, h, a, b, mass, frames = sys.argv[sys.argv.index("--") + 1:]
h, a, b, mass, frames = float(h), float(a), float(b), float(mass), int(frames)
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.fps = 24; sc.frame_start = 1; sc.frame_end = frames + 1
na, nb = int(round(a / h)), int(round(b / h))
# Vertices on the x (a) / z (b) grid in the y = 0 plane.
verts = [(i * h, 0.0, -j * h) for j in range(nb + 1) for i in range(na + 1)]
faces = [(j * (na + 1) + i, j * (na + 1) + i + 1, (j + 1) * (na + 1) + i + 1, (j + 1) * (na + 1) + i)
         for j in range(nb) for i in range(na)]
me = bpy.data.meshes.new("m"); me.from_pydata(verts, [], faces); me.update()
ob = bpy.data.objects.new("m", me); sc.collection.objects.link(ob)
if kind == "tensile":
    pins = [k for k, v in enumerate(verts) if v[2] > -1e-9]
else:
    pins = [k for k, v in enumerate(verts) if v[0] < 1e-9]
vg = ob.vertex_groups.new(name="pin"); vg.add(pins, 1.0, "REPLACE")
mod = ob.modifiers.new("Cloth", "CLOTH"); st = mod.settings
st.quality = 5; st.mass = mass; st.vertex_group_mass = "pin"
mod.collision_settings.use_collision = False
mod.point_cache.frame_start = 1; mod.point_cache.frame_end = frames + 1
for f in range(1, frames + 2):
    sc.frame_set(f)
    if f in (frames // 2, frames + 1):
        dg = bpy.context.evaluated_depsgraph_get(); e = ob.evaluated_get(dg); m = e.to_mesh()
        co = np.array([v.co[:] for v in m.vertices]).reshape(nb + 1, na + 1, 3)
        e.to_mesh_clear()
        if kind == "tensile":
            # mean strain of the vertical edges in the middle column
            col = co[:, na // 2, :]
            seg = np.linalg.norm(np.diff(col, axis=0), axis=1)
            print("MEMB tensile h %.4f W %.3f L %.3f mass %.3g frame %d mean_strain %.5f top_strain %.5f" % (
                h, a, b, mass, f, seg.mean() / h - 1, seg[:3].mean() / h - 1))
        else:
            tip = co[:, na, :]
            drop = -(tip[:, 2] - np.array([-j * h for j in range(nb + 1)])).mean()
            print("MEMB shear h %.4f L %.3f H %.3f mass %.3g frame %d drop %.5f out_of_plane %.5f" % (
                h, a, b, mass, f, drop, np.abs(co[:, :, 1]).max()))
sys.stdout.flush(); os._exit(0)
