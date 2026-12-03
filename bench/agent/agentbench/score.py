# SPDX-License-Identifier: MIT OR Apache-2.0
"""Scores an exported GLB against a task's `score` rules. Same code for both surfaces.

Rules (all optional; every rule present must pass):
  watertight: true          every component closed, manifold, consistently wound, positive volume
  components: {eq|min|max}  connected parts (welded per mesh primitive)
  genus: {eq}               sum of component genus (through-holes; needs watertight)
  bbox: {size:[x,y,z], tol_rel, tol_abs, horizontal_any_order}
  volume: {value, tol_rel}  total enclosed volume
  max_tris: n               triangle budget of the file
  ground: {tol}             lowest point at up = 0
  centered: {tol}           bbox centre at x = 0, z = 0
  proportions: {height:[lo,hi], width:[lo,hi], depth:[lo,hi]}   width >= depth (horizontal, any order)
  sections: [{at, width, tol_abs}]   larger horizontal extent of the cut at up = at
  section_max: [{at, max, from_ground}]   larger horizontal extent at up = at is at most max
  ranges: {size|min|max|center: [[lo, hi] | null] * 3}   bbox bounds per axis (x, y, z)
  inside_points / outside_points: [[x, y, z], ...]   point-in-solid tests (ray parity)
  skin: {joints:[names], sum_tol, regions:[{axis, gt, lt, bone, share}]}   every mesh skinned to a
        skin with those joints, each vertex's weights sum to 1, and in each region at least `share`
        of the vertices have `bone` as their largest influence
  nodes: {name: {rules...}}   the same rules on the mesh nodes with that name (case ignored; a
        Blender-style ".001" suffix ignored); {"absent": true} requires that no such node exists
Up is +Y (glTF).
"""
from __future__ import annotations

import re

from . import geom
from .glb import GlbError, load_glb


def _norm_name(n):
    return re.sub(r"\.\d{3}$", "", n or "").lower()


def _extra_checks(prims, rules, check, bb):
    if "ranges" in rules:
        center = [(bb["min"][k] + bb["max"][k]) / 2 for k in range(3)]
        vals = {"size": bb["size"], "min": bb["min"], "max": bb["max"], "center": center}
        for key, lims in rules["ranges"].items():
            for k, lim in enumerate(lims):
                if lim is None:
                    continue
                v = vals[key][k]
                check(f"{key}.{'xyz'[k]}", lim[0] <= v <= lim[1], round(v, 5), lim)
    for s in rules.get("section_max", []):
        y = bb["min"][1] + s["at"] if s.get("from_ground", False) else s["at"]
        ext = geom.section_extent(prims, y)
        got = ext[0] if ext else None
        check(f"section_max@{s['at']}", got is not None and got <= s["max"], None if got is None else round(got, 5),
              f"<= {s['max']}")
    for s in rules.get("section_min", []):
        y = bb["min"][1] + s["at"] if s.get("from_ground", False) else s["at"]
        ext = geom.section_extent(prims, y)
        got = ext[0] if ext else None
        check(f"section_min@{s['at']}", got is not None and got >= s["min"], None if got is None else round(got, 5),
              f">= {s['min']}")
    for pt in rules.get("inside_points", []):
        check(f"inside{tuple(pt)}", geom.point_inside(prims, pt), geom.point_inside(prims, pt), True)
    for pt in rules.get("outside_points", []):
        check(f"outside{tuple(pt)}", not geom.point_inside(prims, pt), not geom.point_inside(prims, pt), True)
    if "skin" in rules:
        r = rules["skin"]
        unskinned = [p["node"] for p in prims if "skin" not in p or any(x is None for x in p["skin"]["jw"])]
        check("skin.all_skinned", not unskinned, unskinned, [])
        sk = [p for p in prims if "skin" in p and all(x is not None for x in p["skin"]["jw"])]
        names = set(n for p in sk for n in p["skin"]["joints"])
        check("skin.joints", set(r.get("joints", [])) <= names and bool(sk), sorted(names), r.get("joints", []))
        tol = r.get("sum_tol", 0.01)
        bad = sum(1 for p in sk for j, w in p["skin"]["jw"] if abs(sum(w) - 1.0) > tol or min(w) < -1e-6)
        check("skin.weights_sum_to_1", bad == 0 and bool(sk), bad, f"0 vertices off by > {tol}")
        for reg in r.get("regions", []):
            ax, lo, hi = reg.get("axis", 1), reg.get("gt", -1e30), reg.get("lt", 1e30)
            n = hit = 0
            for p in sk:
                for q, (j, w) in zip(p["positions"], p["skin"]["jw"]):
                    if lo < q[ax] < hi:
                        n += 1
                        k = max(range(len(w)), key=lambda i: w[i])
                        hit += p["skin"]["joints"][j[k]] == reg["bone"]
            share = hit / n if n else 0.0
            check(f"skin.region[{lo},{hi}]->{reg['bone']}", n > 0 and share >= reg.get("share", 0.9),
                  {"vertices": n, "share": round(share, 3)}, f">= {reg.get('share', 0.9)}")


def _within(v, target, tol_rel=0.0, tol_abs=0.0):
    return abs(v - target) <= max(abs(target) * tol_rel, tol_abs)


def score_prims(prims, rules):
    m = geom.analyze(prims)
    checks = []

    def check(name, ok, value, expected):
        checks.append({"name": name, "ok": bool(ok), "value": value, "expected": expected})

    comps = m["components"]
    bb = m["bbox"]
    total_vol = sum(c["volume"] for c in comps)
    metrics = {
        "triangles": m["triangles"], "components": len(comps),
        "closed_components": sum(1 for c in comps if c["closed"]),
        "open_components": sum(1 for c in comps if not c["closed"]),
        "inverted_components": sum(1 for c in comps if c["closed"] and c["volume"] <= 0),
        "boundary_edges": sum(c["boundary_edges"] for c in comps),
        "nonmanifold_edges": sum(c["nonmanifold_edges"] for c in comps),
        "degenerate_triangles": m["degenerate_triangles"],
        "genus": sum(c["genus"] for c in comps) if comps and all(c["closed"] for c in comps) else None,
        "volume": round(total_vol, 6),
        "bbox": {k: [round(v, 6) for v in bb[k]] for k in ("min", "max", "size")} if bb else None,
    }
    if not comps:
        check("non_empty", False, 0, "> 0 triangles")
        return {"passed": False, "checks": checks, "metrics": metrics}

    if rules.get("watertight"):
        ok = metrics["open_components"] == 0 and metrics["inverted_components"] == 0
        check("watertight", ok, {"open": metrics["open_components"], "inverted": metrics["inverted_components"],
                                 "boundary_edges": metrics["boundary_edges"], "nonmanifold_edges": metrics["nonmanifold_edges"]},
              "all parts closed, outward")
    if "components" in rules:
        r, n = rules["components"], len(comps)
        ok = (("eq" not in r or n == r["eq"]) and ("min" not in r or n >= r["min"]) and ("max" not in r or n <= r["max"]))
        check("components", ok, n, r)
    if "genus" in rules:
        g = metrics["genus"]
        check("genus", g is not None and g == rules["genus"]["eq"], g, rules["genus"]["eq"])
    if "max_tris" in rules:
        check("max_tris", m["triangles"] <= rules["max_tris"], m["triangles"], f"<= {rules['max_tris']}")
    size = bb["size"]
    if "bbox" in rules:
        r = rules["bbox"]
        want, tr, ta = r["size"], r.get("tol_rel", 0.01), r.get("tol_abs", 0.0)
        got = list(size)
        if r.get("horizontal_any_order"):
            got = [max(size[0], size[2]), size[1], min(size[0], size[2])]
            want = [max(want[0], want[2]), want[1], min(want[0], want[2])]
        ok = all(_within(g, w, tr, ta) for g, w in zip(got, want))
        check("bbox", ok, [round(v, 4) for v in got], {"size": want, "tol_rel": tr, "tol_abs": ta})
    if "volume" in rules:
        r = rules["volume"]
        check("volume", _within(total_vol, r["value"], r.get("tol_rel", 0.03)), round(total_vol, 3),
              {"value": r["value"], "tol_rel": r.get("tol_rel", 0.03)})
    if "ground" in rules:
        check("ground", abs(bb["min"][1]) <= rules["ground"].get("tol", 1e-3), round(bb["min"][1], 5), 0)
    if "centered" in rules:
        cx = (bb["min"][0] + bb["max"][0]) / 2
        cz = (bb["min"][2] + bb["max"][2]) / 2
        tol = rules["centered"].get("tol", 1e-3)
        check("centered", abs(cx) <= tol and abs(cz) <= tol, [round(cx, 4), round(cz, 4)], [0, 0])
    if "proportions" in rules:
        r = rules["proportions"]
        dims = {"height": size[1], "width": max(size[0], size[2]), "depth": min(size[0], size[2])}
        for k, (lo, hi) in r.items():
            check(f"proportions.{k}", lo <= dims[k] <= hi, round(dims[k], 4), [lo, hi])
    for s in rules.get("sections", []):
        y = bb["min"][1] + s["at"] if s.get("from_ground", True) else s["at"]
        ext = geom.section_extent(prims, y)
        got = ext[0] if ext else None
        check(f"section@{s['at']}", got is not None and _within(got, s["width"], 0.0, s.get("tol_abs", 0.5)),
              None if got is None else round(got, 4), s["width"])
    _extra_checks(prims, rules, check, bb)
    for name, r in rules.get("nodes", {}).items():
        sub = [p for p in prims if _norm_name(p.get("node", p["name"].split("#")[0])) == name.lower()]
        if r.get("absent"):
            check(f"node:{name}.absent", not sub, len(sub), 0)
            continue
        check(f"node:{name}.exists", bool(sub), len(sub), ">= 1")
        if sub:
            for c in score_prims(sub, r)["checks"]:
                checks.append({**c, "name": f"node:{name}.{c['name']}"})
    return {"passed": all(c["ok"] for c in checks), "checks": checks, "metrics": metrics}


def score_glb(path, rules):
    try:
        prims = load_glb(path)
    except (OSError, GlbError, KeyError, ValueError) as e:
        return {"passed": False, "checks": [{"name": "load", "ok": False, "value": str(e), "expected": "readable GLB"}], "metrics": {}}
    return score_prims(prims, rules)
