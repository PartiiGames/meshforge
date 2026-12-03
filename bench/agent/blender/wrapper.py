# SPDX-License-Identifier: MIT OR Apache-2.0
"""Runs one agent script inside Blender (`blender -b [scene.blend] --python wrapper.py -- SCRIPT BLEND RESULT`).

Fresh scene (no BLEND yet): factory settings with no objects. The script's stdout is
captured; on success the scene is saved to BLEND (via a temp file, so a crash never
leaves a half-written scene); on an exception nothing is saved, so the next call starts
from the previous state. RESULT gets {"ok", "stdout", "traceback"} as JSON.
"""
import contextlib
import io
import json
import os
import sys
import traceback

import bmesh
import bpy
import math
import mathutils
from mathutils import Euler, Matrix, Vector

script, blend, result = sys.argv[sys.argv.index("--") + 1:][:3]
if not os.path.exists(blend):
    bpy.ops.wm.read_factory_settings(use_empty=True)

with open(script) as f:
    src = f.read()
ns = {"__name__": "__main__", "bpy": bpy, "bmesh": bmesh, "math": math, "mathutils": mathutils,
      "Vector": Vector, "Matrix": Matrix, "Euler": Euler}
buf = io.StringIO()
ok, tb = True, ""
try:
    with contextlib.redirect_stdout(buf):
        exec(compile(src, "script.py", "exec"), ns)
except SystemExit as e:
    if e.code not in (None, 0):
        ok, tb = False, f"SystemExit: {e.code}"
except BaseException as e:  # noqa: BLE001 - report every failure to the agent
    ok = False
    t = e.__traceback__.tb_next if e.__traceback__ is not None else None
    tb = "".join(traceback.format_exception(type(e), e, t))

if ok:
    tmp = blend + ".tmp.blend"
    try:
        bpy.ops.wm.save_as_mainfile(filepath=tmp, check_existing=False, copy=True)
        os.replace(tmp, blend)
    except BaseException as e:  # noqa: BLE001
        ok, tb = False, f"the scene could not be saved: {e}"

with open(result, "w") as f:
    json.dump({"ok": ok, "stdout": buf.getvalue(), "traceback": tb}, f)
