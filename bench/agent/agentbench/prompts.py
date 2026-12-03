# SPDX-License-Identifier: MIT OR Apache-2.0
"""Builds the self-contained brief a fresh subagent receives for one run.

Both briefs share subagent/common.md (rules, the two commands, what is checked, the
task) and differ only in the surface reference: for meshforge, docs/command-api.md (the
API's own agent docs, read at build time so the brief tracks the API) minus sections
the tasks cannot use (file import/export, UV unwrapping, limits); for Blender,
subagent/blender.md, a bpy modelling reference written for this benchmark at
comparable depth.
"""
from __future__ import annotations

import hashlib
import os

HERE = os.path.dirname(os.path.abspath(__file__))
AGENT_DIR = os.path.dirname(HERE)
REPO = os.path.dirname(os.path.dirname(AGENT_DIR))
SUB = os.path.join(AGENT_DIR, "subagent")
DROP_SECTIONS = ("### import_gltf", "### import_obj", "### export_glb", "### set_limits", "### uv_unwrap")
LABEL = {"meshforge": "meshforge", "blender": "Blender"}
EXAMPLE = {
    "meshforge": '[{"op":"create_primitive","kind":"cube","name":"box","size":2,"center":[0,1,0]},\n'
                 ' {"op":"query","object":"box","include":["counts","bbox"]}]',
    "blender": 'bpy.ops.mesh.primitive_cube_add(size=2, location=(0, 0, 1))\n'
               'print(bpy.context.active_object.dimensions)',
}
SEMANTICS = {
    "meshforge": "The input is JSON commands for meshforge's command API, applied to this run's persistent session; "
                 "the output is the API's JSON reply (details under \"meshforge reference\").",
    "blender": "The input is a Python script run inside Blender on this run's persistent scene; the output is what "
               "the script printed and `exit: ok`, or the traceback and `exit: error` (details under \"Blender reference\").",
}


def _read(path):
    with open(path, encoding="utf-8") as f:
        return f.read()


def command_api_doc():
    out, skip = [], False
    for line in _read(os.path.join(REPO, "docs", "command-api.md")).splitlines():
        if line.startswith("#"):
            skip = line.strip() in DROP_SECTIONS
            if line.startswith("# "):   # page title: the brief has its own
                continue
            line = "##" + line          # nest under "### Command API"
        if not skip:
            out.append(line)
    return "\n".join(out).strip() + "\n"


def surface_reference(surface, blender_version="5.0.1"):
    if surface == "meshforge":
        return _read(os.path.join(SUB, "meshforge.md")).replace("{command_api}", command_api_doc())
    if surface == "blender":
        return _read(os.path.join(SUB, "blender.md")).replace("{blender_version}", blender_version)
    raise ValueError(surface)


def brief(surface, task, tool, run_dir, glb, max_chars=8000, blender_version="5.0.1"):
    text = _read(os.path.join(SUB, "common.md"))
    for k, v in {"{title}": task["title"], "{surface_label}": LABEL[surface], "{tool}": tool, "{run_dir}": run_dir,
                 "{glb}": glb, "{input_example}": EXAMPLE[surface], "{call_semantics}": SEMANTICS[surface],
                 "{max_chars}": str(max_chars), "{task_prompt}": task["prompt"]}.items():
        text = text.replace(k, v)
    return text.replace("{surface_reference}", surface_reference(surface, blender_version)).rstrip() + "\n"


def sizes(blender_version="5.0.1"):
    """Sizes of what differs between the surfaces (the reference) and of a whole brief."""
    out = {}
    for s in ("meshforge", "blender"):
        ref = surface_reference(s, blender_version)
        out[s] = {"reference_chars": len(ref), "reference_words": len(ref.split()),
                  "reference_est_tokens": len(ref) // 4, "sha256": hashlib.sha256(ref.encode()).hexdigest()[:16]}
    return out
