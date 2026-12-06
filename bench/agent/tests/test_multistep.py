# SPDX-License-Identifier: MIT OR Apache-2.0
"""Multi-step (edit) tasks: starting files, the new scorer rules, briefs. Pure Python, no
meshforge or Blender needed (tasks_ms/dryrun.py covers both surfaces end to end)."""
import glob
import hashlib
import json
import os
import sys
import tempfile
import unittest

AGENT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, AGENT)

from agentbench import geom, prompts, shapes  # noqa: E402
from agentbench.glb import load_glb, write_scene  # noqa: E402
from agentbench.score import score_glb, score_prims  # noqa: E402
from agentbench.starts import STARTS, write_start  # noqa: E402
from collect import load_task, score_steps  # noqa: E402

TASKS = sorted(glob.glob(os.path.join(AGENT, "tasks_ms", "*.json")))


class Starts(unittest.TestCase):
    def test_every_task_has_a_deterministic_closed_start_that_fails_step_1(self):
        self.assertEqual(len(TASKS), len(STARTS))
        with tempfile.TemporaryDirectory() as d:
            for f in TASKS:
                t = json.load(open(f))
                a, b = os.path.join(d, "a.glb"), os.path.join(d, "b.glb")
                self.assertEqual(write_start(t["id"], a), write_start(t["id"], b), t["id"])
                prims = load_glb(a)
                for p in prims:
                    for c in geom.analyze([p])["components"]:
                        self.assertTrue(c["closed"] and c["volume"] > 0, (t["id"], p["node"]))
                self.assertFalse(score_glb(a, t["steps"][0]["score"])["passed"], t["id"])
                self.assertTrue(2 <= len(t["steps"]) <= (12 if t["id"] == "ms_tavern" else 4), t["id"])  # tavern: the long session

    def test_robot_arm_start_is_skinned(self):
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "arm.glb")
            write_start("ms_robot_arm", p)
            arm = load_glb(p)[0]
            self.assertEqual(arm["skin"]["joints"], ["base", "fore"])
            self.assertTrue(all(abs(sum(w) - 1) < 1e-6 for _, w in arm["skin"]["jw"]))


class Rules(unittest.TestCase):
    def test_point_inside(self):
        prims = [{"name": "b", "node": "b", "positions": shapes.box(0, 0, 0, 2, 2, 2)[0],
                  "triangles": shapes.box(0, 0, 0, 2, 2, 2)[1]}]
        self.assertTrue(geom.point_inside(prims, [0.1, 0.2, 0.3]))
        self.assertFalse(geom.point_inside(prims, [1.5, 0, 0]))
        tube = shapes.tube_path([(0, 0, 0), (0, 10, 0)], 2, 1, seg=32)
        prims = [{"name": "t", "node": "t", "positions": tube[0], "triangles": tube[1]}]
        self.assertFalse(geom.point_inside(prims, [0, 5, 0]))      # in the bore
        self.assertTrue(geom.point_inside(prims, [1.5, 5, 0]))     # in the wall

    def test_nodes_names_and_absent(self):
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "s.glb")
            write_scene(p, [{"name": "Lid.001", "mesh": shapes.box(0, 0, 0, 1, 1, 1)}])
            self.assertTrue(score_glb(p, {"nodes": {"lid": {"watertight": True}, "box": {"absent": True}}})["passed"])
            self.assertFalse(score_glb(p, {"nodes": {"lid": {"absent": True}}})["passed"])
            self.assertFalse(score_glb(p, {"nodes": {"box": {"watertight": True}}})["passed"])

    def test_ranges_and_section_max(self):
        m = shapes.box_minmax((0, 0, 0), (1, 2, 3))
        prims = [{"name": "b", "node": "b", "positions": m[0], "triangles": m[1]}]
        self.assertTrue(score_prims(prims, {"ranges": {"size": [[0.9, 1.1], None, None], "max": [None, [1.9, 2.1], None]}})["passed"])
        self.assertFalse(score_prims(prims, {"ranges": {"center": [None, None, [0, 1]]}})["passed"])
        self.assertTrue(score_prims(prims, {"section_max": [{"at": 1.0, "max": 3.01}]})["passed"])
        self.assertFalse(score_prims(prims, {"section_max": [{"at": 1.0, "max": 2.0}]})["passed"])

    def test_skin_rules(self):
        t = load_task("ms_robot_arm")
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "arm.glb")
            write_start("ms_robot_arm", p)
            r = score_glb(p, t["steps"][1]["score"])
            failed = {c["name"] for c in r["checks"] if not c["ok"]}
            # the start is skinned and its weights are fine, but it has no claw above 1.0 m
            self.assertIn("skin.region[1.001,1e+30]->fore", failed)
            self.assertNotIn("skin.weights_sum_to_1", failed)
            # an unskinned extra mesh fails all_skinned
            nodes = [{"name": "arm", "mesh": shapes.square_column(0, 0, 0.1, 0, 1, 10), "weights": None},
                     {"name": "claw", "mesh": shapes.box(0, 1.075, 0, 0.2, 0.15, 0.1)}]
            write_scene(p, nodes)
            self.assertIn("skin.all_skinned", {c["name"] for c in score_glb(p, t["steps"][1]["score"])["checks"] if not c["ok"]})

    def test_score_steps_needs_every_step(self):
        t = load_task("ms_cabinet")
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "s.glb")
            write_start("ms_cabinet", p)
            r = score_steps(t, [p])
            self.assertFalse(r["passed"])
            self.assertIn("steps", {c["name"] for c in r["checks"] if not c["ok"]})


class Briefs(unittest.TestCase):
    def test_same_task_text_on_both_surfaces(self):
        for f in TASKS:
            t = json.load(open(f))
            glbs = [f"/x/s{k}.glb" for k in range(1, len(t["steps"]) + 1)]
            out = {s: prompts.brief_edit(s, t, "tool.py", "/run", glbs, "SKILL") for s in ("meshforge", "blender")}
            for s, (first, follow) in out.items():
                self.assertEqual(len(follow), len(t["steps"]) - 1)
                for part in (t["start_text"], t["units_text"], t["steps"][0]["prompt"]):
                    self.assertIn(part, first, (t["id"], s))
                for k, st in enumerate(t["steps"][1:]):
                    self.assertIn(st["prompt"], follow[k])
            self.assertEqual(out["meshforge"][1], out["blender"][1])   # follow-ups are identical
            self.assertEqual("weights" in out["meshforge"][0].split("## The model")[0], bool(t.get("weights")))

    def test_props_state_their_size_limits(self):
        for f in glob.glob(os.path.join(AGENT, "tasks", "prop_*.json")):
            t = json.load(open(f))
            self.assertIn("Checked size limits", t["prompt"], t["id"])
            hi = t["score"]["proportions"]["depth"][1]
            self.assertIn(f"{hi:g} m", t["prompt"], t["id"])


if __name__ == "__main__":
    unittest.main()
