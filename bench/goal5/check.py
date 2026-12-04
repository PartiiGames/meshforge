#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Automatic checks of one goal-5 run: final GLB geometry, the call log, the triangle budget.

usage: check.py RUN_DIR [--budget N]  -> prints one JSON object (also written to RUN_DIR/check.json).
Closed = every edge shared by exactly two consistently oriented triangles; inside_out = a closed
shell with negative volume; tiny = shells under 0.1% of the asset's bbox diagonal (floating junk).
"""
import json, math, pathlib, re, sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from glb import load_glb  # noqa: E402
from geom import analyze  # noqa: E402


def budget_of(prompt):
    m = re.search(r"[Uu]nder ([\d.]+)\s*k triangles", prompt)
    return int(float(m.group(1)) * 1000) if m else None


def main():
    run = pathlib.Path(sys.argv[1]).resolve()
    asset = run.name
    prompt = (pathlib.Path(__file__).resolve().parent / "prompts" / f"{asset}.txt").read_text().strip()
    out = {"asset": asset, "budget": budget_of(prompt)}
    calls = [json.loads(l) for l in (run / "calls.jsonl").read_text().splitlines() if l.strip()] if (run / "calls.jsonl").exists() else []
    by = {}
    for c in calls:
        by[c["sub"]] = by.get(c["sub"], 0) + 1
    out["calls"] = {"total": len(calls), "by_sub": by, "failed": sum(1 for c in calls if c["exit"] != 0)}
    if calls:
        out["calls"]["span_s"] = round(calls[-1]["t0"] + calls[-1]["dur_s"] - calls[0]["t0"], 1)
        out["calls"]["tool_s"] = round(sum(c["dur_s"] for c in calls), 2)
    glb = run / "final.glb"
    if not glb.exists():
        out["glb"] = None
    else:
        prims = load_glb(str(glb))
        a = analyze(prims)
        comps = a["components"]
        diag = math.sqrt(sum(s * s for s in a["bbox"]["size"])) if a["bbox"] else 0
        tiny = [c for c in comps if math.dist(c["bbox_min"], c["bbox_max"]) < 1e-3 * diag]
        out["glb"] = {
            "bytes": glb.stat().st_size, "objects": len(prims), "triangles": a["triangles"],
            "shells": len(comps), "closed_shells": sum(c["closed"] for c in comps),
            "open_shells": sum(not c["closed"] for c in comps),
            "boundary_edges": sum(c["boundary_edges"] for c in comps),
            "nonmanifold_edges": sum(c["nonmanifold_edges"] for c in comps),
            "inside_out_shells": sum(1 for c in comps if c["closed"] and c["volume"] < 0),
            "tiny_shells": len(tiny), "degenerate_triangles": a["degenerate_triangles"],
            "bbox_size": [round(s, 3) for s in a["bbox"]["size"]] if a["bbox"] else None,
            "min_y": round(a["bbox"]["min"][1], 4) if a["bbox"] else None,
        }
        g = out["glb"]
        import json as _j, struct as _s
        _d = glb.read_bytes(); _n = _s.unpack("<I", _d[12:16])[0]; _js = _j.loads(_d[20:20 + _n])
        g["skins"] = len(_js.get("skins", [])); g["joints"] = sum(len(s["joints"]) for s in _js.get("skins", []))
        g["pose"] = (run / "pose.json").exists()
        g["closed_valid"] = g["open_shells"] == 0 and g["inside_out_shells"] == 0 and g["nonmanifold_edges"] == 0
        g["in_budget"] = out["budget"] is None or g["triangles"] <= out["budget"]
    (run / "check.json").write_text(json.dumps(out, indent=1))
    print(json.dumps(out))


if __name__ == "__main__":
    main()
