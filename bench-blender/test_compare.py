#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Tests of compare.py's speed claims: which rows reach the geometric mean.

  python3 -m unittest discover -s bench-blender -p 'test_*.py'
"""

import contextlib
import io
import json
import os
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import compare  # noqa: E402
import cases_select  # noqa: E402


def q(verdict, agree=None, mean=(1.0, 1.0)):
    m = {"mean": {"meshforge": mean[0], "blender": mean[1]}}
    if agree is not None:
        m["vs_meshforge_reference"] = {"references_agree": {"psnr_db": agree}}
    return {"status": "ok", "verdict": verdict, "metrics": m}


class SpeedCell(unittest.TestCase):
    def kind(self, qc, board=None, cm=True, note=None):
        mc = {"status": "ok"}
        if board is not None:
            mc["board"] = board
        if note is not None:
            mc["board_note"] = note
        return compare.speed_cell(300.0, 100.0, mc, qc, cm)

    def test_claiming_verdicts_count(self):
        for v in ("match", "within tolerance"):
            self.assertEqual(self.kind(q(v)), ("**3.00x**", "counted"))

    def test_other_verdicts_are_bracketed(self):
        self.assertEqual(self.kind(q("differs"))[1], "differs")
        self.assertEqual(self.kind(q("worse than Blender"))[1], "differs")
        for v in ("unjudged (no reference)", "unjudged (reported)", "unjudged (own reference)",
                  "reported (different output types)", "reported (council)", ""):
            text, kind = self.kind(q(v))
            self.assertEqual(kind, "not judged", v)
            self.assertTrue(text.startswith("(3.00x, not judged"), text)

    def test_missing_quality_is_withheld(self):
        self.assertEqual(self.kind(None), ("withheld", "withheld"))
        self.assertEqual(self.kind({"status": "error"}), ("withheld", "withheld"))

    def test_count_mismatch_is_bracketed(self):
        self.assertEqual(self.kind(q("match"), cm=False), ("(3.00x)", "mismatch"))

    def test_board_kinds_never_count(self):
        for b in ("no_blender_equivalent", "reference", "no_claim", "denoised_no_claim", "denoised_matched_psnr",
                  "coverage_caveat"):
            self.assertEqual(self.kind(q("within tolerance", agree=50.0), board=b)[1], "board", b)
        text, kind = self.kind(q("within tolerance"), board="no_claim", note="sampler fix pending")
        self.assertIn("no claim: sampler fix pending", text)

    def test_coverage_caveat_is_bracketed_with_its_note(self):
        text, kind = self.kind(q("no worse on silhouette IoU"), board="coverage_caveat")
        self.assertEqual(kind, "board")
        self.assertEqual(text, "(3.00x, speed claim shown separately: coverage accuracy worse than Blender, "
                               "README Hair-card bake)")

    def test_unknown_board_kind_is_bracketed(self):
        text, kind = self.kind(q("within tolerance"), board="denoised_matched_psrn")
        self.assertEqual(kind, "board")
        self.assertIn("unknown board kind", text)

    def test_denoised_claim_needs_verdict_and_agreeing_refs(self):
        ok = self.kind(q("within tolerance", agree=58.9, mean=(0.8267, 0.8240)), board="denoised_matched_psnr")[0]
        self.assertIn("matched PSNR", ok)
        self.assertIn("mean bias +0.3%", ok)
        for qc in (q("within tolerance"),                       # refs not compared
                   q("within tolerance", agree=13.6),           # refs disagree
                   q("differs", agree=58.9),                    # verdict
                   q("unjudged (no reference)", agree=58.9)):
            text, kind = self.kind(qc, board="denoised_matched_psnr")
            self.assertEqual(kind, "board")
            self.assertIn("no claim", text)
            self.assertNotIn("matched PSNR", text)
        text = self.kind(q("within tolerance", agree=58.9), board="denoised_no_claim")[0]
        self.assertIn("no claim", text)


class GeometricMean(unittest.TestCase):
    def test_only_judged_rows_reach_the_mean(self):
        rows = [  # name, blender ms, ours ms, verdict, board
            ("judged_a", 400.0, 100.0, "within tolerance", None),
            ("judged_b", 100.0, 100.0, "match", None),
            ("differs", 900.0, 100.0, "differs", None),
            ("unjudged", 900.0, 100.0, "unjudged (no reference)", None),
            ("reported", 900.0, 100.0, "reported (council)", None),
            ("no_claim", 900.0, 100.0, "within tolerance", "no_claim"),
            ("typo", 900.0, 100.0, "within tolerance", "refrence"),
            ("caveat", 900.0, 100.0, "within tolerance", "coverage_caveat"),
        ]
        # Memory (KiB, ours / Blender): only the two counted rows reach the memory
        # mean; unjudged, differs and board rows are bracketed with their reason.
        mem = {"judged_a": (2048, 8192), "judged_b": (2048, 2048), "caveat": (25600, 9128960),
               "differs": (2048, 61440), "unjudged": (2048, 30720), "no_claim": (2048, 20480)}
        with tempfile.TemporaryDirectory() as d:
            res = lambda side: {"schema": "meshforge-bench-results/1", "node": "n", "threads": 4, "cases": [
                dict({"name": n, "status": "ok", "median_ms": bt if side == "b" else mt},
                     **({"board": bd} if bd and side == "m" else {}),
                     **({"mem": {"status": "ok", "method": "t", "peak_kib": 1,
                                 "op_peak_extra_kib": mem[n][0 if side == "m" else 1]}} if mem.get(n) else {}))
                for n, bt, mt, _, bd in rows]}
            for f, doc in (("blender.json", res("b")), ("meshforge.json", res("m")),
                           ("quality.json", {"schema": "meshforge-bench-quality/1", "cases": [
                               {"name": n, "status": "ok", "verdict": v} for n, _, _, v, _ in rows]})):
                with open(os.path.join(d, f), "w") as fh:
                    json.dump(doc, fh)
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                compare.main([d])
        text = out.getvalue()
        # geometric mean of 4x and 1x only.
        self.assertIn("Geometric-mean speed-up over 2 cases: **2.00x**", text)
        self.assertIn("3 case(s) have a quality verdict other than", text)
        self.assertIn("(9.00x, unknown board kind", text)
        self.assertIn("(9.00x, speed claim shown separately", text)
        # memory: geometric mean of 4x and 1x only; every other row bracketed.
        mline = [l for l in text.splitlines() if l.startswith("Geometric-mean memory ratio")]
        self.assertEqual(len(mline), 1)
        self.assertIn("over 2 cases", mline[0])
        self.assertIn("**2.00x**; 1 of 2 use less memory", mline[0])
        self.assertIn("(356.60x, coverage_caveat)", text)
        self.assertIn("| (30.00x, quality differs) |", text)
        self.assertIn("| (15.00x, not judged) |", text)
        self.assertIn("| (10.00x, no_claim) |", text)


class BoardFallback(unittest.TestCase):
    def test_cases_board_fills_in(self):
        with tempfile.TemporaryDirectory() as d:
            cp = os.path.join(d, "cases.json")
            with open(cp, "w") as fh:
                json.dump({"cases": [{"name": "a", "board": "no_claim", "board_note": "why"}, {"name": "b"}]}, fh)
            mcases = {"a": {"name": "a"}, "b": {"name": "b", "board": "reference"}}
            compare.fill_board_kinds(mcases, compare.load_case_meta([cp]))
        self.assertEqual(mcases["a"]["board"], "no_claim")
        self.assertEqual(mcases["a"]["board_note"], "why")
        self.assertEqual(mcases["b"]["board"], "reference")

    def test_cases_flag_replaces_the_default_files(self):
        # bake_thickness_torus_1k is no_blender_equivalent in the default cases.json;
        # with --cases naming another file, that board kind must not apply.
        self.assertEqual(compare.load_case_meta()["bake_thickness_torus_1k"].get("board"), "no_blender_equivalent")
        with tempfile.TemporaryDirectory() as d:
            cp = os.path.join(d, "only.json")
            with open(cp, "w") as fh:
                json.dump({"cases": [{"name": "other", "board": "no_claim"}]}, fh)
            meta = compare.load_case_meta([cp])
            self.assertEqual(set(meta), {"other"})
            n = "bake_thickness_torus_1k"
            docs = {"blender.json": {"schema": "meshforge-bench-results/1", "cases": [{"name": n, "status": "ok", "median_ms": 300.0}]},
                    "meshforge.json": {"schema": "meshforge-bench-results/1", "cases": [{"name": n, "status": "ok", "median_ms": 100.0}]},
                    "quality.json": {"schema": "meshforge-bench-quality/1", "cases": [{"name": n, "status": "ok", "verdict": "match"}]}}
            for f, doc in docs.items():
                with open(os.path.join(d, f), "w") as fh:
                    json.dump(doc, fh)
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                compare.main([d, "--cases", cp])
        self.assertIn("Geometric-mean speed-up over 1 cases: **3.00x**", out.getvalue())
        self.assertNotIn("no Blender equivalent", out.getvalue())


class SceneCases(unittest.TestCase):
    def test_scene_rows_never_reach_the_mean_or_the_tally(self):
        # Every row of cases-scene.json is no_claim: even judged, faster and
        # with the board kind only in the cases file, none may count.
        here = os.path.dirname(os.path.abspath(__file__))
        cp = os.path.join(here, "cases-scene.json")
        with open(cp) as fh:
            scene = [c["name"] for c in json.load(fh)["cases"]]
        self.assertGreaterEqual(len(scene), 6)
        meta = compare.load_case_meta([cp])
        for n in scene:
            self.assertEqual(meta[n].get("board"), "no_claim", n)
        with tempfile.TemporaryDirectory() as d:
            ocp = os.path.join(d, "other.json")
            with open(ocp, "w") as fh:
                json.dump({"cases": [{"name": "plain"}]}, fh)
            names = scene + ["plain"]
            res = lambda ms: {"schema": "meshforge-bench-results/1", "cases": [
                {"name": n, "status": "ok", "median_ms": ms} for n in names]}
            docs = {"blender.json": res(300.0), "meshforge.json": res(100.0),
                    "quality.json": {"schema": "meshforge-bench-quality/1", "cases": [
                        {"name": n, "status": "ok", "verdict": "within tolerance"} for n in names]}}
            for f, doc in docs.items():
                with open(os.path.join(d, f), "w") as fh:
                    json.dump(doc, fh)
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                compare.main([d, "--cases", cp, "--cases", ocp])
        text = out.getvalue()
        self.assertIn("Geometric-mean speed-up over 1 cases: **3.00x**", text)
        self.assertEqual(text.count("(3.00x, no claim:"), len(scene))


class DenoisedCases(unittest.TestCase):
    def test_every_denoised_case_has_a_denoised_board_kind(self):
        here = os.path.dirname(os.path.abspath(__file__))
        seen = 0
        for f in ("cases.json", "cases-bake.json"):
            with open(os.path.join(here, f)) as fh:
                for c in json.load(fh)["cases"]:
                    if compare.is_denoised(c):
                        seen += 1
                        self.assertIn(c.get("board"), ("denoised_matched_psnr", "denoised_no_claim"), c["name"])
        self.assertGreaterEqual(seen, 10)

    def test_denoised_case_without_board_is_treated_as_denoised(self):
        with tempfile.TemporaryDirectory() as d:
            cp = os.path.join(d, "cases.json")
            with open(cp, "w") as fh:
                json.dump({"cases": [{"name": "dn", "meshforge_params": {"denoise": 3}},
                                     {"name": "dn0", "meshforge_params": {"denoise": 0}},
                                     {"name": "dn_op", "op_params": {"denoise": 2}},
                                     {"name": "dn_set", "board": "no_claim", "meshforge_params": {"denoise": 3}}]}, fh)
            meta = compare.load_case_meta([cp])
        res = {n: {"status": "ok"} for n in ("dn", "dn0", "dn_op", "dn_set")}
        compare.fill_board_kinds(res, meta)
        self.assertEqual(res["dn"]["board"], "denoised_matched_psnr")
        self.assertNotIn("board", res["dn0"])
        self.assertEqual(res["dn_op"]["board"], "denoised_matched_psnr")
        self.assertEqual(res["dn_set"]["board"], "no_claim")
        # Such a row stays out of the mean even with a claiming verdict.
        self.assertEqual(compare.speed_cell(300.0, 100.0, res["dn"], q("within tolerance", agree=35.0), True)[1], "board")

    def test_a_results_own_denoise_field_decides(self):
        meta = {"dn": {"denoise": 3}, "plain": {"denoise": 0}, "nometa": {}}
        res = {"dn": {"status": "ok", "denoise": 0},       # result says not denoised: plain row
               "plain": {"status": "ok", "denoise": 2},    # result says denoised: bracketed
               "nometa": {"status": "ok", "denoise": 1},   # not in any cases file
               "explicit": {"status": "ok", "denoise": 3, "board": "denoised_no_claim"}}
        compare.fill_board_kinds(res, meta)
        self.assertNotIn("board", res["dn"])
        self.assertEqual(res["plain"]["board"], "denoised_matched_psnr")
        self.assertEqual(res["nometa"]["board"], "denoised_matched_psnr")
        self.assertEqual(res["explicit"]["board"], "denoised_no_claim")


class RepeatedEdits(unittest.TestCase):
    def run_rows(self, verdict, board=None):
        with tempfile.TemporaryDirectory() as d:
            mc = {"name": "vn", "status": "ok", "median_ms": 100.0, "extra": {"repeated_edits": {"median_ms": 10.0}}}
            if board:
                mc["board"] = board
            docs = {"blender.json": {"schema": "meshforge-bench-results/1", "cases": [{"name": "vn", "status": "ok", "median_ms": 300.0}]},
                    "meshforge.json": {"schema": "meshforge-bench-results/1", "cases": [mc]},
                    "quality.json": {"schema": "meshforge-bench-quality/1", "cases": [{"name": "vn", "status": "ok", "verdict": verdict}]}}
            for f, doc in docs.items():
                with open(os.path.join(d, f), "w") as fh:
                    json.dump(doc, fh)
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                compare.main([d, "--cases", os.path.join(d, "none.json")])
        text = out.getvalue()
        row = [l for l in text.splitlines() if "(repeated edits) |" in l][0]
        geo = [l for l in text.splitlines() if l.startswith("Geometric-mean speed-up")]
        return row, geo

    def test_bracket_rules(self):
        row, geo = self.run_rows("match")
        self.assertIn("| 30.00x |", row)
        # Only the main row (3x) reaches the mean, never the 30x repeated-edits row.
        self.assertEqual(geo, ["Geometric-mean speed-up over 1 cases: **3.00x**; 1 of 1 at 2x or better."])
        for verdict, board, cell in (("unjudged (no reference)", None, "(30.00x, not judged: unjudged (no reference))"),
                                     ("differs", None, "(30.00x, quality differs)"),
                                     ("match", "no_claim", "(30.00x, no claim")):
            row, geo = self.run_rows(verdict, board=board)
            self.assertIn(cell, row)
            self.assertEqual(geo, [], (verdict, board))


class FullRunSelection(unittest.TestCase):
    def test_reference_and_planned_cases_are_skipped(self):
        spec = {"cases": [{"name": "a"}, {"name": "b", "status": "active"}, {"name": "p", "status": "planned"},
                          {"name": "r", "status": "reference"}]}
        self.assertEqual([c["name"] for c in cases_select.full_run_cases(spec)], ["a", "b"])

    def test_the_16k_lightmap_references_are_reference_only(self):
        here = os.path.dirname(os.path.abspath(__file__))
        with open(os.path.join(here, "cases-bake.json")) as fh:
            spec = json.load(fh)
        names = {c["name"] for c in cases_select.full_run_cases(spec)}
        for n in ("bake_lightmap_room_1k_ref16k", "bake_lightmap_room_1k_ref16k_s2", "bake_lightmap_room_1k_ref",
                  "bake_ao_terrain_1k_ref", "bake_ao_terrain_2k_ref"):
            self.assertNotIn(n, names)
        self.assertIn("bake_lightmap_room_1k_s8", names)


class RefShaMismatch(unittest.TestCase):
    def qc(self, matches):
        c = q("within tolerance", agree=34.0)
        c["metrics"]["reference_check"] = {"blender": {"path": "/r/blender/x.f32", "matches": matches},
                                           "meshforge": {"path": "/r/meshforge/x.f32", "matches": True}}
        return c

    def test_a_mismatched_ref_blocks_the_denoised_claim(self):
        ok = compare.speed_cell(300.0, 100.0, {"status": "ok", "board": "denoised_matched_psnr"}, self.qc(True), True)[0]
        self.assertIn("matched PSNR", ok)
        bad = compare.speed_cell(300.0, 100.0, {"status": "ok", "board": "denoised_matched_psnr"}, self.qc(False), True)[0]
        self.assertIn("no claim: ref sha differs from refs/SHA256SUMS", bad)
        self.assertEqual(compare.ref_mismatches(self.qc(False)), ["/r/blender/x.f32"])
        self.assertEqual(compare.ref_mismatches(self.qc(None)), [])

    def test_a_mismatched_ref_blocks_raw_rows_too(self):
        text, kind = compare.speed_cell(300.0, 100.0, {"status": "ok"}, self.qc(False), True)
        self.assertEqual(kind, "unverified ref")
        self.assertIn("(3.00x, no claim: ref sha differs from refs/SHA256SUMS)", text)
        self.assertEqual(compare.speed_cell(300.0, 100.0, {"status": "ok"}, self.qc(True), True)[1], "counted")

    def test_unreadable_sums_block_every_claim(self):
        c = self.qc(None)
        c["metrics"]["reference_check"]["sums"] = {"status": "missing", "error": "x: not found"}
        for mc in ({"status": "ok"}, {"status": "ok", "board": "denoised_matched_psnr"}):
            text, kind = compare.speed_cell(300.0, 100.0, mc, c, True)
            self.assertEqual(kind, "unverified ref")
            self.assertIn("no claim: refs/SHA256SUMS not readable", text)
        # A row with no reference check at all (most ops) is not affected.
        self.assertIsNone(compare.ref_problem(q("match")))

    def test_an_unlisted_env_ref_blocks_the_claim(self):
        c = self.qc(None)
        c["metrics"]["reference_check"]["blender"].update(source="env", listed_sha256=None)
        c["metrics"]["reference_check"]["sums"] = {"status": "ok"}
        for mc in ({"status": "ok"}, {"status": "ok", "board": "denoised_matched_psnr"}):
            text, kind = compare.speed_cell(300.0, 100.0, mc, c, True)
            self.assertEqual(kind, "unverified ref")
            self.assertIn("not listed in refs/SHA256SUMS", text)
        self.assertEqual(compare.ref_unlisted(c), ["/r/blender/x.f32"])
        # A same-run reference from the run folder may be unlisted.
        c["metrics"]["reference_check"]["blender"]["source"] = "run"
        self.assertEqual(compare.ref_unlisted(c), [])
        self.assertEqual(compare.speed_cell(300.0, 100.0, {"status": "ok"}, c, True)[1], "counted")

    def test_the_board_warns(self):
        with tempfile.TemporaryDirectory() as d:
            mem = lambda k: {"status": "ok", "method": "t", "peak_kib": 1, "op_peak_extra_kib": k}
            docs = {"blender.json": {"schema": "meshforge-bench-results/1", "cases": [{"name": "lm", "status": "ok", "median_ms": 300.0, "mem": mem(8192)}]},
                    "meshforge.json": {"schema": "meshforge-bench-results/1", "cases": [{"name": "lm", "status": "ok", "median_ms": 100.0, "mem": mem(2048)}]},
                    "quality.json": {"schema": "meshforge-bench-quality/1", "cases": [dict(self.qc(False), name="lm")]}}
            for f, doc in docs.items():
                with open(os.path.join(d, f), "w") as fh:
                    json.dump(doc, fh)
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                compare.main([d, "--cases", os.path.join(d, "none.json")])
        self.assertIn("WARNING: lm: ref sha differs from refs/SHA256SUMS (/r/blender/x.f32)", out.getvalue())
        self.assertIn("| (4.00x, no claim: reference not verified) |", out.getvalue())
        self.assertNotIn("Geometric-mean", out.getvalue())
        self.assertIn("1 case(s) were judged against a converged reference that refs/SHA256SUMS does not vouch for", out.getvalue())
        self.assertIn("left out of the mean: lm.", out.getvalue())


class ClothSelfDistance(unittest.TestCase):
    @staticmethod
    def sides(bd, md, b_on=True):
        bc = {"extra": {"self_collision": b_on, "self_collision_settings": {"self_distance_min": bd}}}
        mc = {"extra": {"self_radius": md}}
        return bc, mc

    def test_within_one_percent_matches(self):
        self.assertIsNone(compare.self_distance_mismatch(*self.sides(0.004000000189989805, 0.003999372012913227)))
        # Rows with no self-collision on either side are not checked.
        self.assertIsNone(compare.self_distance_mismatch({"extra": {}}, {"extra": {}}))

    def test_a_mismatch_is_named(self):
        self.assertIn("more than 1 %", compare.self_distance_mismatch(*self.sides(0.015, 0.004)))
        self.assertIn("on in Blender and off in ours", compare.self_distance_mismatch(*self.sides(0.004, None)))
        self.assertIn("off in Blender and on in ours", compare.self_distance_mismatch(*self.sides(0.004, 0.004, b_on=False)))

    def test_the_board_fails_on_a_mismatch(self):
        def run(bd):
            with tempfile.TemporaryDirectory() as d:
                bc, mc = self.sides(bd, 0.004)
                docs = {"blender.json": {"schema": "meshforge-bench-results/1", "cases": [dict(bc, name="cl", status="ok", median_ms=300.0)]},
                        "meshforge.json": {"schema": "meshforge-bench-results/1", "cases": [dict(mc, name="cl", status="ok", median_ms=100.0)]},
                        "quality.json": {"schema": "meshforge-bench-quality/1", "cases": [dict(q("match"), name="cl")]}}
                for f, doc in docs.items():
                    with open(os.path.join(d, f), "w") as fh:
                        json.dump(doc, fh)
                out = io.StringIO()
                with contextlib.redirect_stdout(out):
                    rc = compare.main([d, "--cases", os.path.join(d, "none.json")])
                return rc, out.getvalue()
        rc, text = run(0.004)
        self.assertEqual(rc, 0, text)
        rc, text = run(0.015)
        self.assertEqual(rc, 1)
        self.assertIn("WARNING: cl: Blender's self distance 0.015 m differs from ours 0.004 m", text)


if __name__ == "__main__":
    unittest.main()
