# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Peirce cantilever on Blender's default cloth (black box, public API only).
# A strip clamped at x <= 0, free overhang l along +x, gravity -Z. Prints the
# tip chord angle and the bending length c = l (cos(t/2) / (8 tan t))^(1/3).
#   blender -b --factory-startup --python cantilever.py -- h l mass quality frames [preset [g]]
# With a preset name (Cotton, Denim, Leather, Rubber, Silk: Blender's own
# cloth presets, applied through bpy.ops.script.execute_preset; or Wool,
# cloth_presets.CUSTOM), the
# preset's stiffness and damping are used; mass and quality still come from
# the arguments (a quality of 0 keeps the preset's). `g` (default 9.81)
# sets gravity: at rest the shape depends on m·g over the stiffness, so a
# heavier mass under weaker gravity is nearly the same test (Cotton, 3840
# frames: 3e-4 kg at 9.81 rests at 69.7°, 3e-3 kg at 0.981 swings about
# 66-69°). Tried for Silk, which has no spring damping: it never came to
# rest either way.
# Clean-room note: our own code; Blender is driven only through its public
# Python API. bench-blender/README.md "Cloth bending" and "Cloth presets"
# have the results.
import math, os, sys
import bpy, bmesh
import numpy as np
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cloth_presets import apply_preset

args = sys.argv[sys.argv.index("--") + 1:]
h, l, mass, quality, frames = [float(x) for x in args[:5]]
quality, frames = int(quality), int(frames)
preset = args[5] if len(args) > 5 and args[5] != "default" else None
grav = float(args[6]) if len(args) > 6 else 9.81
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.fps = 24; sc.frame_start = 1; sc.frame_end = frames + 1
sc.gravity = (0.0, 0.0, -grav)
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
if preset:
    apply_preset(ob, mod, preset)
if quality > 0:
    st.quality = quality
quality = st.quality
st.mass = mass; st.vertex_group_mass = "pin"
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
        print("CANT h %.4f l %.3f mass %.3g q %d frame %d tip %.4f %.4f theta %.1f c %.5f preset %s g %.6g" % (
            h, lo, mass, quality, f, co[0], co[2], math.degrees(th), c, preset or "default", grav))
sys.stdout.flush(); os._exit(0)
