# SPDX-License-Identifier: MIT OR Apache-2.0
"""Harness-side export: `blender -b scene.blend --python export.py -- OUT.glb`.

Every object goes through Blender's bundled glTF exporter with modifiers applied and
+Y up (Blender +Z becomes glTF +Y). The scorer reads only mesh primitives.
"""
import os
import sys

import bpy

out = sys.argv[sys.argv.index("--") + 1]
bpy.ops.export_scene.gltf(filepath=out, export_format='GLB', export_apply=True, export_yup=True)
if not os.path.exists(out):
    sys.exit(1)
