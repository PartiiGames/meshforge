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
Up is +Y (glTF).
"""
from __future__ import annotations

from . import geom
from .glb import GlbError, load_glb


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
    return {"passed": all(c["ok"] for c in checks), "checks": checks, "metrics": metrics}


def score_glb(path, rules):
    try:
        prims = load_glb(path)
    except (OSError, GlbError, KeyError, ValueError) as e:
        return {"passed": False, "checks": [{"name": "load", "ok": False, "value": str(e), "expected": "readable GLB"}], "metrics": {}}
    return score_prims(prims, rules)
