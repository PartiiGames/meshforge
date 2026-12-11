# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Blender's built-in cloth presets, applied and read back through the public
# Python API only (bpy.utils.preset_paths + bpy.ops.script.execute_preset).
# Clean-room note: our own code; the preset files are run by Blender, never
# read or copied by us.
#   blender -b --factory-startup --python cloth_presets.py
# prints every preset's settings as Blender reports them after applying it.
import os, sys
import bpy

KEYS = ["quality", "mass", "air_damping", "tension_stiffness", "compression_stiffness",
        "shear_stiffness", "bending_stiffness", "tension_damping", "compression_damping",
        "shear_damping", "bending_damping"]


# Blender has no wool preset. "Wool" is a Blender material set here through
# the public API: each value the geometric mean of Blender's Cotton and
# Denim presets (as read back by this script), rounded; a medium fabric
# between the two, not a measured wool.
CUSTOM = {
    "Wool": dict(quality=8, mass=0.55, air_damping=1.0, tension_stiffness=25.0,
                 compression_stiffness=25.0, shear_stiffness=25.0, bending_stiffness=2.2,
                 tension_damping=11.0, compression_damping=11.0, shear_damping=11.0,
                 bending_damping=0.5),
}


def preset_files():
    out = {}
    for d in bpy.utils.preset_paths("cloth"):
        for f in sorted(os.listdir(d)):
            if f.endswith(".py"):
                out[f[:-3]] = os.path.join(d, f)
    return out


def apply_preset(ob, mod, name):
    """Applies Blender's cloth preset `name` (e.g. "Cotton"), or one of
    CUSTOM, to `mod`."""
    if name in CUSTOM:
        for k, v in CUSTOM[name].items():
            setattr(mod.settings, k, v)
        return
    path = preset_files()[name]
    with bpy.context.temp_override(object=ob, active_object=ob, cloth=mod, modifier=mod):
        r = bpy.ops.script.execute_preset(filepath=path, menu_idname="CLOTH_PT_presets")
    if "FINISHED" not in r:
        raise RuntimeError("preset %s: %s" % (name, r))


if __name__ == "__main__":
    bpy.ops.wm.read_factory_settings(use_empty=True)
    me = bpy.data.meshes.new("m"); me.from_pydata([(0, 0, 0), (1, 0, 0), (1, 1, 0)], [], [(0, 1, 2)])
    ob = bpy.data.objects.new("m", me); bpy.context.scene.collection.objects.link(ob)
    mod = ob.modifiers.new("Cloth", "CLOTH")
    print("PRESET default " + " ".join("%s=%.6g" % (k, getattr(mod.settings, k)) for k in KEYS))
    for name in list(preset_files()) + list(CUSTOM):
        apply_preset(ob, mod, name)
        print("PRESET %s " % name + " ".join("%s=%.6g" % (k, getattr(mod.settings, k)) for k in KEYS))
    sys.stdout.flush(); os._exit(0)
