# SPDX-License-Identifier: MIT OR Apache-2.0
"""The two tool surfaces. Same shape: one tool, one string argument, persistent state,
a failed call changes nothing, the harness exports every mesh to GLB at the end.

* meshforge: `meshforge apply - --session S.mfs` with the commands on stdin; the reply
  is the command API's JSON on stdout.
* blender: `blender -b [scene.blend] --python wrapper.py -- script.py`; the reply is
  what the script printed plus the traceback on error. Blender (GPL) is only run as
  an external program.
"""
from __future__ import annotations

import json
import os
import subprocess
import time

HERE = os.path.dirname(os.path.abspath(__file__))
BLENDER_DIR = os.path.join(os.path.dirname(HERE), "blender")


def truncate(text, limit):
    if len(text) <= limit:
        return text
    head = limit * 3 // 4
    tail = limit - head - 80
    return text[:head] + f"\n... [{len(text) - head - tail} characters cut] ...\n" + text[-tail:]


def _arg(args, key):
    """Accepts the documented string, or an already-parsed JSON value / object with the key."""
    if isinstance(args, str):
        try:
            args = json.loads(args) if args.strip() else {}
        except json.JSONDecodeError as e:
            return None, f"tool arguments are not valid JSON: {e}"
    if not isinstance(args, dict) or key not in args:
        return None, f"missing argument '{key}'"
    v = args[key]
    if not isinstance(v, str):
        v = json.dumps(v)
    return v, None


class MeshforgeSurface:
    name = "meshforge"

    def __init__(self, binary, timeout_s=120):
        self.binary = binary
        self.timeout_s = timeout_s

    def tool(self):
        return {
            "name": "meshforge",
            "description": "Run meshforge JSON commands (one command object or an array, as JSON text) on the "
                           "persistent modelling session. Returns the command API's JSON reply. A failed batch changes nothing.",
            "parameters": {"type": "object", "properties": {"commands": {
                "type": "string", "description": "JSON text: one command object, or an array of command objects applied in order."}},
                "required": ["commands"], "additionalProperties": False},
        }

    def reset(self, workdir):
        self.workdir = workdir
        self.session = os.path.join(workdir, "session.mfs")
        os.makedirs(workdir, exist_ok=True)

    def call(self, args, limit):
        cmds, err = _arg(args, "commands")
        if err:
            return err, False
        try:
            p = subprocess.run([self.binary, "apply", "-", "--session", self.session], input=cmds, text=True,
                               capture_output=True, cwd=self.workdir, timeout=self.timeout_s)
        except subprocess.TimeoutExpired:
            return f"error: meshforge did not finish within {self.timeout_s} s; nothing changed", False
        out = p.stdout.strip() or p.stderr.strip() or f"(no output, exit {p.returncode})"
        shown = truncate(out, limit)
        # keep what was sent and what came back, as the Blender surface does
        n = len([f for f in os.listdir(self.workdir) if f.startswith("call_") and f.endswith(".in.json")]) + 1
        with open(os.path.join(self.workdir, f"call_{n:02d}.in.json"), "w") as f:
            f.write(cmds)
        with open(os.path.join(self.workdir, f"call_{n:02d}.out.json"), "w") as f:
            json.dump({"ok": p.returncode == 0, "exit": p.returncode, "reply": out, "shown": shown,
                       "truncated": shown != out, "stderr": p.stderr[-4000:]}, f)
        return shown, p.returncode == 0

    def export(self, out_glb):
        if not os.path.exists(self.session):
            return False, "no session (no successful tool call)"
        p = subprocess.run([self.binary, "apply", "--session", self.session, "-o", out_glb], text=True,
                           capture_output=True, cwd=self.workdir, timeout=300)
        return p.returncode == 0 and os.path.exists(out_glb), (p.stdout + p.stderr)[-2000:]


class BlenderSurface:
    name = "blender"

    def __init__(self, binary, timeout_s=120):
        self.binary = binary
        self.timeout_s = timeout_s
        self.n = 0

    def tool(self):
        return {
            "name": "blender",
            "description": "Run a Python script inside Blender (background mode, bpy) on the persistent scene. "
                           "Returns what the script printed, and the traceback on error. A failing script changes nothing.",
            "parameters": {"type": "object", "properties": {"script": {
                "type": "string", "description": "Python source to run inside Blender; bpy, bmesh, math, mathutils, Vector, Matrix and Euler are imported."}},
                "required": ["script"], "additionalProperties": False},
        }

    def reset(self, workdir):
        self.workdir = workdir
        self.blend = os.path.join(workdir, "scene.blend")
        self.n = 0
        os.makedirs(workdir, exist_ok=True)

    def _run(self, py, extra, timeout):
        cmd = [self.binary, "-b", "--factory-startup", "--python-exit-code", "1"]
        if os.path.exists(self.blend):
            cmd.append(self.blend)
        cmd += ["--python", py, "--"] + extra
        return subprocess.run(cmd, text=True, capture_output=True, cwd=self.workdir, timeout=timeout,
                              env={**os.environ, "PYTHONDONTWRITEBYTECODE": "1"})

    def call(self, args, limit):
        script, err = _arg(args, "script")
        if err:
            return err, False
        self.n = len([f for f in os.listdir(self.workdir) if f.startswith("call_") and f.endswith(".py")]) + 1
        path = os.path.join(self.workdir, f"call_{self.n:02d}.py")
        with open(path, "w") as f:
            f.write(script)
        result = os.path.join(self.workdir, f"call_{self.n:02d}.out.json")
        try:
            p = self._run(os.path.join(BLENDER_DIR, "wrapper.py"), [path, self.blend, result], self.timeout_s)
        except subprocess.TimeoutExpired:
            return f"exit: error\nBlender did not finish within {self.timeout_s} s; nothing changed", False
        try:
            with open(result) as f:
                r = json.load(f)
        except (OSError, json.JSONDecodeError):
            tail = (p.stdout[-1500:] + "\n" + p.stderr[-1500:]).strip()
            return truncate(f"exit: error\nBlender exited ({p.returncode}) before the script finished:\n{tail}", limit), False
        text = r["stdout"]
        if r["ok"]:
            text = (text + "\nexit: ok").lstrip("\n")
        else:
            text = (text + "\n" + r["traceback"] + "\nexit: error (scene unchanged)").lstrip("\n")
        return truncate(text, limit), bool(r["ok"])

    def export(self, out_glb):
        if not os.path.exists(self.blend):
            return False, "no scene (no successful tool call)"
        p = self._run(os.path.join(BLENDER_DIR, "export.py"), [out_glb], 300)
        return p.returncode == 0 and os.path.exists(out_glb), (p.stdout + p.stderr)[-2000:]


def render_views(meshforge_bin, glb, png):
    """4-view contact sheet (front, side, top, iso) with meshforge's CPU renderer, for the council."""
    t0 = time.monotonic()
    p = subprocess.run([meshforge_bin, "preview", glb, "-o", png, "--views", "front,side,top,iso", "--size", "512"],
                       text=True, capture_output=True, timeout=300)
    return p.returncode == 0 and os.path.exists(png), time.monotonic() - t0


class FarmBlenderSurface(BlenderSurface):
    """Blender on a K2 farm node: one short `k2 compute run` job per call.

    The scene lives in the job cache (`--cache NAME --cache-required`, so every call of
    a run lands on the node that holds it, next to the cached Blender install made by
    the setup job). The wrapper and the script travel base64-encoded in the command;
    the result JSON (and the exported GLB) come back base64-encoded between markers
    in the job's output.
    """

    MAX_SCRIPT = 60000

    def __init__(self, cache="agentbench", run_key="run", blender_version="5.0.1", timeout_s=570):
        super().__init__("blender", timeout_s)
        self.cache = cache
        self.run_key = run_key
        self.blender_version = blender_version

    def _job(self, body):
        import base64
        cmd = ("set -u; C=\"$K2_JOB_CACHE\"; B=\"$C/blender-%s-linux-x64/blender\"; R=\"$C/agentbench/%s\"; mkdir -p \"$R\"; "
               "if [ ! -x \"$B\" ]; then echo '<<<AB_RESULT>>>'; echo; echo '<<<AB_NOBLENDER>>>'; exit 3; fi; %s"
               % (self.blender_version, self.run_key, body))
        import re
        try:
            p = subprocess.run(["k2", "compute", "run", "--no-source", "--cache", self.cache, "--cache-required",
                                "--cpus", "2", "--mem", "4G", "--stall-timeout", "off", "--wait", "--max-wait", "9m",
                                "--", "bash", "-c", cmd], text=True, capture_output=True, timeout=self.timeout_s)
            out, err = p.stdout, p.stderr
        except subprocess.TimeoutExpired as e:
            out = (e.stdout or b"").decode() if isinstance(e.stdout, bytes) else (e.stdout or "")
            err = "timed out"
        if "<<<AB_END>>>" not in out:
            # never let a late job change the scene after the agent was told the call failed
            m = re.search(r"job ([0-9a-f]{8})", out + err)
            if m:
                subprocess.run(["k2", "compute", "cancel", m.group(1)], capture_output=True, timeout=60)
            return None, ("the farm job did not finish within 9 minutes and was cancelled; nothing changed. "
                          + (out[-600:] + err[-400:]).strip())
        payload = out.split("<<<AB_RESULT>>>", 1)[1].split("<<<AB_END>>>", 1)[0]
        if "<<<AB_NOBLENDER>>>" in payload:
            return None, "Blender is not installed in the farm cache (run the setup job first)"
        data = "".join(payload.split("<<<AB_LOG>>>")[0].split())
        log = payload.split("<<<AB_LOG>>>")[1] if "<<<AB_LOG>>>" in payload else ""
        try:
            return base64.b64decode(data) if data else None, base64.b64decode("".join(log.split())).decode("utf-8", "replace") if log.strip() else ""
        except ValueError:
            return None, "could not decode the job output"

    def call(self, args, limit):
        import base64
        script, err = _arg(args, "script")
        if err:
            return err, False
        if len(script) > self.MAX_SCRIPT:
            return f"exit: error\nthe script is {len(script)} characters; the limit is {self.MAX_SCRIPT}", False
        self.n = len([f for f in os.listdir(self.workdir) if f.startswith("call_") and f.endswith(".py")]) + 1
        with open(os.path.join(self.workdir, f"call_{self.n:02d}.py"), "w") as f:
            f.write(script)
        b64 = lambda s: base64.b64encode(s.encode()).decode()
        with open(os.path.join(BLENDER_DIR, "wrapper.py")) as f:
            wrapper = f.read()
        n = f"{self.n:02d}"
        body = (f"echo {b64(wrapper)} | base64 -d > \"$R/wrapper.py\"; echo {b64(script)} | base64 -d > \"$R/call_{n}.py\"; "
                f"rm -f \"$R/call_{n}.json\"; S=''; [ -f \"$R/scene.blend\" ] && S=\"$R/scene.blend\"; "
                f"\"$B\" -b --factory-startup --python-exit-code 1 $S --python \"$R/wrapper.py\" -- \"$R/call_{n}.py\" \"$R/scene.blend\" \"$R/call_{n}.json\" > \"$R/call_{n}.log\" 2>&1; "
                f"echo '<<<AB_RESULT>>>'; [ -f \"$R/call_{n}.json\" ] && base64 -w0 \"$R/call_{n}.json\"; echo; "
                f"echo '<<<AB_LOG>>>'; tail -c 1500 \"$R/call_{n}.log\" | base64 -w0; echo; echo '<<<AB_END>>>'")
        data, log = self._job(body)
        if data is None:
            return truncate(f"exit: error\nBlender did not finish the script:\n{log}", limit), False
        r = json.loads(data)
        with open(os.path.join(self.workdir, f"call_{n}.out.json"), "w") as f:
            json.dump(r, f)
        if r["ok"]:
            text = (r["stdout"] + "\nexit: ok").lstrip("\n")
        else:
            text = (r["stdout"] + "\n" + r["traceback"] + "\nexit: error (scene unchanged)").lstrip("\n")
        return truncate(text, limit), bool(r["ok"])

    def has_scene(self):
        return any(f.endswith(".out.json") and json.load(open(os.path.join(self.workdir, f))).get("ok")
                   for f in os.listdir(self.workdir))

    def export(self, out_glb):
        import base64
        if not self.has_scene():
            return False, "no scene (no successful call)"
        with open(os.path.join(BLENDER_DIR, "export.py")) as f:
            exp = base64.b64encode(f.read().encode()).decode()
        body = (f"echo {exp} | base64 -d > \"$R/export.py\"; rm -f \"$R/final.glb\"; "
                f"\"$B\" -b --factory-startup --python-exit-code 1 \"$R/scene.blend\" --python \"$R/export.py\" -- \"$R/final.glb\" > \"$R/export.log\" 2>&1; "
                f"echo '<<<AB_RESULT>>>'; [ -f \"$R/final.glb\" ] && base64 -w0 \"$R/final.glb\"; echo; "
                f"echo '<<<AB_LOG>>>'; tail -c 1500 \"$R/export.log\" | base64 -w0; echo; echo '<<<AB_END>>>'")
        data, log = self._job(body)
        if not data:
            return False, log
        with open(out_glb, "wb") as f:
            f.write(data)
        return True, log
