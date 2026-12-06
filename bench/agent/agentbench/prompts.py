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
# "trim": also drops sections with no Blender-reference counterpart, so both references are
# about the same length: the per-result field table, decimate (one table row in the Blender
# reference) and undo/redo (Blender has no undo here; both surfaces roll back failed steps).
DROP_TRIM = DROP_SECTIONS + ("### What every result contains", "### decimate", "### undo / redo")
CONTROL_BRIEF = ("This is a control run for a benchmark: it measures the fixed cost of starting an agent.\n\n"
                 "Do not use any tools and do not read anything. Reply with exactly: ok\n")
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


def command_api_doc(trim=False):
    drop = DROP_TRIM if trim else DROP_SECTIONS
    out, skip = [], False
    for line in _read(os.path.join(REPO, "docs", "command-api.md")).splitlines():
        if line.startswith("#"):
            skip = line.strip() in drop
            if line.startswith("# "):   # page title: the brief has its own
                continue
            line = "##" + line          # nest under "### Command API"
        if not skip:
            out.append(line)
    return "\n".join(out).strip() + "\n"


def surface_reference(surface, blender_version="5.0.1", trim=False):
    if surface == "meshforge":
        return _read(os.path.join(SUB, "meshforge.md")).replace("{command_api}", command_api_doc(trim))
    if surface == "blender":
        return _read(os.path.join(SUB, "blender.md")).replace("{blender_version}", blender_version)
    raise ValueError(surface)


def brief(surface, task, tool, run_dir, glb, max_chars=8000, blender_version="5.0.1", trim=False):
    text = _read(os.path.join(SUB, "common.md"))
    for k, v in {"{title}": task["title"], "{surface_label}": LABEL[surface], "{tool}": tool, "{run_dir}": run_dir,
                 "{glb}": glb, "{input_example}": EXAMPLE[surface], "{call_semantics}": SEMANTICS[surface],
                 "{max_chars}": str(max_chars), "{task_prompt}": task["prompt"]}.items():
        text = text.replace(k, v)
    return text.replace("{surface_reference}", surface_reference(surface, blender_version, trim)).rstrip() + "\n"


def sizes(blender_version="5.0.1"):
    """Sizes of the surface references (the only part of a brief that differs)."""
    out = {}
    for name, s, trim in (("meshforge", "meshforge", False), ("meshforge-trim", "meshforge", True), ("blender", "blender", False)):
        ref = surface_reference(s, blender_version, trim)
        out[name] = {"reference_chars": len(ref), "reference_words": len(ref.split()),
                     "est_tokens_chars_div_4": len(ref) // 4, "sha256": hashlib.sha256(ref.encode()).hexdigest()[:16]}
    return out


# ---- v2 briefs (run 2): what a real user of each tool has, plus the tool's own discovery ----
# meshforge: the call step + SKILL.md from main (verbatim) + `meshforge ops` (tool.py ops).
# Blender: the call step + a short guide of the same size + Python introspection inside `call`.
SUB2 = os.path.join(SUB, "v2")
DISCOVERY = {
    "meshforge": ("To look up ops that SKILL.md does not cover, use meshforge's own discovery, `meshforge ops` "
                  "(each lookup is a tool call; the same {max_chars}-character cut applies):\n\n"
                  "```bash\npython3 {tool} --run {run_dir} ops inset bevel\n```\n\n"
                  "`ops` alone lists every op name; `ops OP` shows one op in full (typed fields, defaults, ranges, "
                  "examples); several names give one line of fields per op plus an example (`--long`: in full); "
                  "`--all` prints the whole API (long); `--text` for plain text instead of JSON."),
    "blender": ("To look up the API, use Python introspection inside a `call` (Blender's own discovery; it is a "
                "tool call like any other), for example:\n\n"
                "```python\nprint(bpy.ops.mesh.primitive_cylinder_add.__doc__)\n"
                "print(bmesh.ops.bevel.__doc__)\n"
                "print([p.identifier for p in bpy.types.BooleanModifier.bl_rna.properties])\n```"),
}
# meshforge from token-lean on: `ops OP` (one or several names) is short by default and `--long`
# gives the full entry. make_plan.py --ops-help short selects this wording (same length class).
DISCOVERY_OPS_SHORT = ("To look up ops that SKILL.md does not cover, use meshforge's own discovery, `meshforge ops` "
                       "(each lookup is a tool call; the same {max_chars}-character cut applies):\n\n"
                       "```bash\npython3 {tool} --run {run_dir} ops inset bevel\n```\n\n"
                       "`ops` alone lists every op name; `ops OP [OP...]` shows each op short (summary, fields with "
                       "types and defaults, an example); `--long` in full (every field's doc, errors, reply); "
                       "`--all` prints the whole API (long); `--text` for plain text instead of JSON.")


def use_short_ops_help():
    """Switch the meshforge discovery text to the short-`ops` wording (meshforge >= token-lean)."""
    DISCOVERY["meshforge"] = DISCOVERY_OPS_SHORT


SEMANTICS2 = {
    "meshforge": "The input is JSON commands for meshforge's command API (the `-e` batches in the guide below), applied "
                 "to this run's persistent session; the output is the CLI's reply (details under \"meshforge guide\").",
    "blender": SEMANTICS["blender"].replace("\"Blender reference\"", "\"Blender guide\""),
}


def surface_reference_v2(surface, skill_md, blender_version="5.0.1"):
    if surface == "meshforge":
        return _read(os.path.join(SUB2, "meshforge.md")).replace("{skill_md}", skill_md.strip())
    if surface == "blender":
        return _read(os.path.join(SUB2, "blender.md")).replace("{blender_version}", blender_version)
    raise ValueError(surface)


def brief_v2(surface, task, tool, run_dir, glb, skill_md, max_chars=8000, blender_version="5.0.1"):
    text = _read(os.path.join(SUB2, "common.md"))
    disc = DISCOVERY[surface].replace("{tool}", tool).replace("{run_dir}", run_dir).replace("{max_chars}", str(max_chars))
    for k, v in {"{discovery}": disc, "{title}": task["title"], "{surface_label}": LABEL[surface], "{tool}": tool,
                 "{run_dir}": run_dir, "{glb}": glb, "{input_example}": EXAMPLE[surface],
                 "{call_semantics}": SEMANTICS2[surface], "{max_chars}": str(max_chars),
                 "{task_prompt}": task["prompt"]}.items():
        text = text.replace(k, v)
    return text.replace("{surface_reference}", surface_reference_v2(surface, skill_md, blender_version)).rstrip() + "\n"


# Multi-step edit tasks (run 3): same task text, same starting file on both surfaces.
EDIT_AXES = {
    "meshforge": "Coordinates in the task are the file's (glTF): +Y is up, X is left-right, Z is front-back (+Z is the "
                 "front). meshforge uses these axes directly.",
    "blender": "Coordinates in the task are the file's (glTF): +Y is up, X is left-right, Z is front-back (+Z is the "
               "front). Blender is Z-up: a point (x, y, z) of the task is (x, -z, y) in Blender, and export converts back.",
}
EDIT_WEIGHTS = {
    "meshforge": "Automatic skin weights are a CLI command of meshforge (`meshforge weights`), run for you by:\n\n"
                 "```bash\npython3 {tool} --run {run_dir} weights\n```\n\nIt skins every mesh in the session to the "
                 "starting file's skeleton with automatic weights and loads the result back (object names kept); it "
                 "counts as a tool call.\n",
    "blender": "Automatic skin weights in Blender: select the meshes, make the armature the active object, and run "
               "`bpy.ops.object.parent_set(type='ARMATURE_AUTO')`.\n",
}


def brief_edit(surface, task, tool, run_dir, glbs, skill_md, max_chars=8000, blender_version="5.0.1", per_step=8):
    """(first prompt, [follow-up messages for steps 2..n]) of a multi-step edit task."""
    n = len(task["steps"])
    disc = DISCOVERY[surface].replace("{tool}", tool).replace("{run_dir}", run_dir).replace("{max_chars}", str(max_chars))
    extra = EDIT_WEIGHTS[surface].replace("{tool}", tool).replace("{run_dir}", run_dir) if task.get("weights") else ""
    text = _read(os.path.join(SUB2, "edit.md"))
    for k, v in {"{discovery}": disc, "{extra_command}": extra, "{title}": task["title"], "{surface_label}": LABEL[surface],
                 "{tool}": tool, "{run_dir}": run_dir, "{glb}": glbs[0], "{input_example}": EXAMPLE[surface],
                 "{call_semantics}": SEMANTICS2[surface], "{max_chars}": str(max_chars), "{steps}": str(n),
                 "{max_calls}": str(per_step * n), "{per_step}": str(per_step), "{axes}": EDIT_AXES[surface],
                 "{start_text}": task["start_text"], "{units_text}": task["units_text"],
                 "{step_prompt}": task["steps"][0]["prompt"]}.items():
        text = text.replace(k, v)
    first = text.replace("{surface_reference}", surface_reference_v2(surface, skill_md, blender_version)).rstrip() + "\n"
    follow = [f"## Step {k} of {n}\n\n{st['prompt']}\n\nSave it with `export --out {glbs[k - 1]}`, then reply with one line.\n"
              for k, st in enumerate(task["steps"][1:], 2)]
    return first, follow


CONTROL_MULTI = ["Reply with the single word: ok. Do not use any tools.",
                 "Reply with the single word: ok again. Do not use any tools."]
