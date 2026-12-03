# SPDX-License-Identifier: MIT OR Apache-2.0
import json
import math
import os
import sys
import tempfile
import unittest

AGENT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, AGENT)

from agentbench import geom, glb, prompts  # noqa: E402
from agentbench.score import score_glb, score_prims  # noqa: E402
import collect  # noqa: E402


def prim(name, pt):
    p, t = pt
    return {"name": name, "positions": p, "triangles": t}


def torus(R, r, n=24, m=12):
    pos, tris = [], []
    for i in range(n):
        a = 2 * math.pi * i / n
        for j in range(m):
            b = 2 * math.pi * j / m
            pos.append(((R + r * math.cos(b)) * math.cos(a), r * math.sin(b), (R + r * math.cos(b)) * math.sin(a)))
    idx = lambda i, j: (i % n) * m + (j % m)
    for i in range(n):
        for j in range(m):
            a, b, c, d = idx(i, j), idx(i + 1, j), idx(i + 1, j + 1), idx(i, j + 1)
            tris += [(a, c, b), (a, d, c)]
    return pos, tris


def task(tid):
    with open(os.path.join(AGENT, "tasks", f"{tid}.json")) as f:
        return json.load(f)


class GeomTests(unittest.TestCase):
    def test_box_closed_volume_genus(self):
        c = geom.analyze([prim("b", glb.box(0, 0, 0, 1, 2, 3))])["components"][0]
        self.assertTrue(c["closed"])
        self.assertAlmostEqual(c["volume"], 6.0, places=5)
        self.assertEqual(c["genus"], 0)

    def test_torus_genus_one(self):
        p, t = torus(1.0, 0.3)
        c = geom.analyze([prim("t", (p, t))])["components"][0]
        self.assertTrue(c["closed"])
        self.assertEqual(c["genus"], 1)
        self.assertGreater(c["volume"], 0)

    def test_inverted_is_detected(self):
        p, t = glb.box(0, 0, 0, 1, 1, 1)
        r = score_prims([prim("b", (p, [(a, c, b) for a, b, c in t]))], {"watertight": True})
        self.assertFalse(r["passed"])
        self.assertEqual(r["metrics"]["inverted_components"], 1)

    def test_open_mesh_fails_watertight(self):
        p, t = glb.box(0, 0, 0, 1, 1, 1)
        r = score_prims([prim("b", (p, t[:-2]))], {"watertight": True})
        self.assertFalse(r["passed"])
        self.assertEqual(r["metrics"]["open_components"], 1)
        self.assertIsNone(r["metrics"]["genus"])

    def test_split_vertices_are_welded(self):
        # every triangle with its own vertices (as an exporter splitting at hard edges does)
        p, t = glb.box(0, 0, 0, 1, 1, 1)
        P, T = [], []
        for a, b, c in t:
            T.append((len(P), len(P) + 1, len(P) + 2))
            P += [p[a], p[b], p[c]]
        r = score_prims([prim("b", (P, T))], {"watertight": True, "components": {"eq": 1}})
        self.assertTrue(r["passed"], r["checks"])

    def test_touching_objects_stay_separate(self):
        a = prim("a", glb.box(0, 0.5, 0, 1, 1, 1))
        b = prim("b", glb.box(0, 1.5, 0, 1, 1, 1))   # shares a face plane and its corners with a
        r = score_prims([a, b], {"watertight": True, "components": {"eq": 2}})
        self.assertTrue(r["passed"], r["checks"])

    def test_section_extent(self):
        p, t = glb.cylinder(0, 0, 0, 15, 40, 64)
        ext = geom.section_extent([prim("c", (p, t))], 20)
        self.assertAlmostEqual(ext[0], 30, delta=0.1)


class TaskSpecTests(unittest.TestCase):
    def test_all_specs_valid(self):
        files = sorted(os.listdir(os.path.join(AGENT, "tasks")))
        self.assertEqual(len(files), 16)
        kinds = [task(f[:-5])["kind"] for f in files]
        self.assertEqual(kinds.count("part"), 6)
        self.assertEqual(kinds.count("prop"), 10)
        for f in files:
            t = task(f[:-5])
            self.assertTrue(t["prompt"] and t["title"] and t["score"])
            self.assertIn("max_tris", t["score"])
            self.assertTrue(t["score"].get("watertight"))

    def test_ideal_nut_passes_and_solid_prism_fails(self):
        t = task("part_hex_nut")
        R = 17 / math.sqrt(3)
        outer = glb.cylinder(0, 0, 0, R, 8, 6)
        # a hex prism with no hole: genus 0 and too much volume
        r = score_prims([prim("n", outer)], t["score"])
        self.assertFalse(r["passed"])
        names = {c["name"] for c in r["checks"] if not c["ok"]}
        self.assertEqual(names, {"genus", "volume"})

    def test_table_rules(self):
        t = task("prop_table")
        parts = [prim("top", glb.box(0, 0.735, 0, 1.6, 0.05, 0.9))]
        for i, (x, z) in enumerate([(0.72, 0.37), (-0.72, 0.37), (0.72, -0.37), (-0.72, -0.37)]):
            parts.append(prim(f"leg{i}", glb.box(x, 0.355, z, 0.07, 0.71, 0.07)))
        self.assertTrue(score_prims(parts, t["score"])["passed"])
        lifted = [{**p, "positions": [(x, y + 0.1, z) for x, y, z in p["positions"]]} for p in parts]
        r = score_prims(lifted, t["score"])
        self.assertEqual({c["name"] for c in r["checks"] if not c["ok"]}, {"ground"})
        self.assertFalse(score_prims(parts[:3], t["score"])["passed"])   # too few parts

    def test_shaft_sections(self):
        t = task("part_stepped_shaft")
        parts = []
        y = 0
        for d, h in ((30, 40), (24, 60), (16, 30)):
            parts.append(glb.cylinder(0, y, 0, d / 2, h, 64))
            y += h
        # three touching cylinders as separate shells: sections and bbox pass, components != 1
        r = score_prims([prim(f"s{i}", p) for i, p in enumerate(parts)], t["score"])
        failed = {c["name"] for c in r["checks"] if not c["ok"]}
        self.assertEqual(failed, {"components"})


class GlbTests(unittest.TestCase):
    def test_roundtrip_with_node_translation(self):
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "x.glb")
            p, t = glb.box(0, 0, 0, 2, 2, 2)
            glb.write_glb(path, [("a", p, t, (0, 1, 0)), ("b", p, t, (5, 1, 0))])
            prims = glb.load_glb(path)
            self.assertEqual(len(prims), 2)
            r = score_glb(path, {"watertight": True, "components": {"eq": 2}, "ground": {"tol": 1e-6}})
            self.assertTrue(r["passed"], r["checks"])
            self.assertAlmostEqual(r["metrics"]["volume"], 16.0, places=4)

    def test_two_material_closed_cube_is_one_closed_part(self):
        # exporters write one primitive per material, each with its own (duplicated) vertices
        p, t = glb.box(0, 0.5, 0, 1, 1, 1)
        parts = []
        for tris in (t[:4], t[4:]):            # 2 faces "glass", 4 faces "iron"
            used = sorted({v for tri in tris for v in tri})
            remap = {v: i for i, v in enumerate(used)}
            parts.append(([p[v] for v in used], [tuple(remap[v] for v in tri) for tri in tris]))
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "x.glb")
            glb.write_glb_multi(path, [("cube", parts, None), ("other", [glb.box(3, 0.5, 0, 1, 1, 1)], None)])
            prims = glb.load_glb(path)
            self.assertEqual(len(prims), 2)          # one entry per node, primitives merged
            r = score_glb(path, {"watertight": True, "components": {"eq": 2}, "genus": {"eq": 0}})
            self.assertTrue(r["passed"], r["checks"])
            self.assertAlmostEqual(r["metrics"]["volume"], 2.0, places=4)

    def test_garbage_file_fails_cleanly(self):
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "x.glb")
            open(path, "wb").write(b"not a glb")
            r = score_glb(path, {"watertight": True})
            self.assertFalse(r["passed"])


class CollectTests(unittest.TestCase):
    def test_pass_at_k(self):
        self.assertEqual(collect.pass_at_k(3, 0, 3), 0.0)
        self.assertEqual(collect.pass_at_k(3, 1, 3), 1.0)
        self.assertAlmostEqual(collect.pass_at_k(3, 1, 1), 1 / 3)
        self.assertIsNone(collect.pass_at_k(1, 1, 3))

    def test_summary_ratios(self):
        rows = []
        for surface, toks, passes in (("meshforge", 1000, [True, True, True]), ("blender", 2000, [True, False, False])):
            for seed, ok in enumerate(passes):
                rows.append({"model": "m", "surface": surface, "task": "t1", "seed": seed, "tokens": toks, "passed": ok})
        s = collect.summarise(rows)
        g = {(x["model"], x["surface"]): x for x in s["groups"]}
        self.assertAlmostEqual(g[("m", "meshforge")]["tokens_per_passed_task"], 1000)
        self.assertAlmostEqual(g[("m", "blender")]["tokens_per_passed_task"], 6000)
        self.assertAlmostEqual(g[("m", "blender")]["pass@1"], 1 / 3)
        self.assertEqual(g[("m", "blender")]["pass@3"], 1.0)
        self.assertAlmostEqual(s["ratios"]["m"]["tokens_per_passed_task"], 1000 / 6000)


class CollectNetTests(unittest.TestCase):
    def test_net_tokens_and_ratio(self):
        rows = [{"model": "m", "surface": "meshforge", "task": "t", "seed": 1, "tokens": 50000, "passed": True},
                {"model": "m", "surface": "blender", "task": "t", "seed": 1, "tokens": 60000, "passed": True}]
        controls = [{"tokens": 39000}, {"tokens": 40000}, {"tokens": 45000}]
        s = collect.summarise(rows, controls)
        self.assertEqual(s["control"]["baseline_median"], 40000)
        g = {x["surface"]: x for x in s["groups"] if x["model"] == "m"}
        self.assertEqual(g["meshforge"]["net_tokens_per_passed_task"], 10000)
        self.assertEqual(g["blender"]["mean_net_tokens_per_run"], 20000)
        self.assertAlmostEqual(s["ratios"]["m"]["net_tokens_per_passed_task"], 0.5)
        self.assertIsNone(collect.summarise(rows)["ratios"]["m"]["net_tokens_per_passed_task"])

    def test_paths_and_usage_match_on_basename(self):
        with tempfile.TemporaryDirectory() as d:
            os.makedirs(os.path.join(d, "runs", "t__meshforge__s1"))
            os.makedirs(os.path.join(d, "glb"))
            open(os.path.join(d, "glb", "t__meshforge__s1.glb"), "wb").write(b"x")
            m = collect.resolve({"run": "/elsewhere/runs/t__meshforge__s1", "glb": "/elsewhere/glb/t__meshforge__s1.glb"}, d)
            self.assertEqual(m["run"], os.path.join(d, "runs", "t__meshforge__s1"))
            self.assertEqual(m["glb"], os.path.join(d, "glb", "t__meshforge__s1.glb"))
            self.assertEqual(collect.run_key({"run": "/a/b/t__meshforge__s1/"}), "t__meshforge__s1")
            self.assertEqual(collect.run_key({"surface": "control", "task": "control", "seed": 2, "run": "control__none__s2"}),
                             "control__none__s2")


class BriefTests(unittest.TestCase):
    def test_trim_matches_blender_length_and_control_is_tiny(self):
        mf = len(prompts.surface_reference("meshforge", trim=True))
        bl = len(prompts.surface_reference("blender"))
        self.assertLess(abs(mf - bl) / bl, 0.05)
        full = prompts.surface_reference("meshforge")
        for sec in ("### Command API", "#### create_primitive", "#### boolean", "#### select", "#### query"):
            self.assertIn(sec, prompts.surface_reference("meshforge", trim=True), sec)
        self.assertIn("#### decimate", full)
        self.assertIn("Reply with exactly: ok", prompts.CONTROL_BRIEF)

    def test_briefs_match_and_are_self_contained(self):
        t = task("prop_chair")
        sizes = {}
        for s in ("meshforge", "blender"):
            b = prompts.brief(s, t, "/kit/tool.py", "/runs/r1", "/out/r1.glb")
            self.assertIn(t["prompt"], b)
            self.assertIn("python3 /kit/tool.py --run /runs/r1 call", b)
            self.assertIn("python3 /kit/tool.py --run /runs/r1 export --out /out/r1.glb", b)
            self.assertIn("12 tool calls in total", b)
            self.assertNotIn("{", b.split("## The task")[0].replace("{\"op\"", "").replace("{'FINISHED'}", ""))
            sizes[s] = len(prompts.surface_reference(s))
        ratio = sizes["meshforge"] / sizes["blender"]
        self.assertTrue(0.8 < ratio < 1.25, f"reference sizes differ too much: {sizes}")


if __name__ == "__main__":
    unittest.main()
