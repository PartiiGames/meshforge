# SPDX-License-Identifier: MIT OR Apache-2.0
"""Harness-side preload: `blender -b --factory-startup --python import_start.py -- START.glb SCENE.blend`.

An empty scene, then Blender's bundled glTF importer reads the task's starting file (+Y up
becomes +Z up), and the scene is saved as the run's first state. Object names are the file's
node names. Mesh objects the importer adds on its own (bone display shapes such as
"Icosphere") are removed, so the scene holds exactly the file's meshes (plus its armature).
"""
import json
import struct
import sys

import bpy

start, blend = sys.argv[sys.argv.index("--") + 1:][:2]
with open(start, "rb") as f:
    data = f.read()
jlen = struct.unpack_from("<I", data, 12)[0]
gltf = json.loads(data[20:20 + jlen])
mesh_nodes = {n.get("name") for n in gltf.get("nodes", []) if "mesh" in n}

bpy.ops.wm.read_factory_settings(use_empty=True)
bpy.ops.import_scene.gltf(filepath=start)
for o in list(bpy.context.scene.objects):
    if o.type == 'ARMATURE' and o.pose:
        for pb in o.pose.bones:
            pb.custom_shape = None
for o in list(bpy.context.scene.objects):
    if o.type == 'MESH' and o.name not in mesh_nodes:
        bpy.data.objects.remove(o, do_unlink=True)
bpy.data.orphans_purge(do_recursive=True)
bpy.ops.object.select_all(action='DESELECT')
bpy.ops.wm.save_as_mainfile(filepath=blend, check_existing=False)
print("objects:", sorted((o.name, o.type) for o in bpy.context.scene.objects))
