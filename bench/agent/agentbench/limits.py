# SPDX-License-Identifier: MIT OR Apache-2.0
"""The "Checked limits:" sentence of a task: every rule in its `score`, in words, with the
exact numbers and tolerances score.py uses. Generated from the rules, so the text cannot
drift from the checks. Same sentence on both surfaces."""
from __future__ import annotations

AX = "xyz"


def n(v, u=""):
    s = f"{v:.6g}"
    if "e" in s:
        s = f"{v:.6f}".rstrip("0").rstrip(".")
    return s + (f" {u}" if u else "")


def _tol(w, tr, ta):
    return max(abs(w) * tr, ta)


def _pt(p, u):
    return "(" + ", ".join(n(c) for c in p) + ")" + (f" {u}" if u else "")


def _rules(r, u, top=False):
    out = []
    if r.get("watertight"):
        out.append("every part a closed solid with outward-facing normals" if top else "a closed solid with outward-facing normals")
    if "components" in r:
        c = r["components"]
        word = lambda k: f"{k} separate part{'s' if k != 1 else ''}"
        if "eq" in c:
            out.append("one single connected part" if c["eq"] == 1 else f"exactly {word(c['eq'])}")
        if "min" in c:
            out.append(f"at least {word(c['min'])}")
        if "max" in c:
            out.append(f"at most {word(c['max'])}")
    if "genus" in r:
        g = r["genus"]["eq"]
        out.append("no through-holes" if g == 0 else f"exactly {g} through-hole{'s' if g != 1 else ''} in total")
    if "max_tris" in r:
        out.append(f"at most {r['max_tris']} triangles")
    if "bbox" in r:
        b = r["bbox"]
        tr, ta = b.get("tol_rel", 0.01), b.get("tol_abs", 0.0)
        w = b["size"]
        if b.get("horizontal_any_order"):
            lo, hi = sorted([w[0], w[2]])
            out.append(f"overall size: height {n(w[1], u)} (±{n(_tol(w[1], tr, ta), u)}), larger horizontal size "
                       f"{n(hi, u)} (±{n(_tol(hi, tr, ta), u)}), smaller horizontal size {n(lo, u)} (±{n(_tol(lo, tr, ta), u)})")
        else:
            out.append("size " + " x ".join(f"{n(v, u)}" for v in w) + " along x, y (up), z (each within ±"
                       + ", ±".join(n(_tol(v, tr, ta), u) for v in w) + ")")
    if "volume" in r:
        v = r["volume"]
        tr = v.get("tol_rel", 0.03)
        out.append(f"total volume {n(v['value'])} {u}³ (±{n(tr * 100)}%)")
    if "ground" in r:
        out.append(f"lowest point at up = 0 (±{n(r['ground'].get('tol', 1e-3), u)})")
    if "centered" in r:
        out.append(f"bounding-box centre at x = 0, z = 0 (±{n(r['centered'].get('tol', 1e-3), u)})")
    if "proportions" in r:
        p = r["proportions"]
        names = {"height": "overall height", "width": "the larger horizontal size", "depth": "the smaller horizontal size"}
        for k in ("height", "width", "depth"):
            if k in p:
                lo, hi = p[k]
                out.append(f"{names[k]} at most {n(hi, u)}" if lo == 0 else f"{names[k]} {n(lo)}-{n(hi, u)}")
    for s in r.get("sections", []):
        where = f"{n(s['at'], u)} above the lowest point" if s.get("from_ground", True) else f"height {n(s['at'], u)}"
        out.append(f"at {where}, the horizontal cross-section's larger size is {n(s['width'], u)} (±{n(s.get('tol_abs', 0.5), u)})")
    for key, word in (("section_max", "at most"), ("section_min", "at least")):
        for s in r.get(key, []):
            where = f"{n(s['at'], u)} above the lowest point" if s.get("from_ground", False) else f"height {n(s['at'], u)}"
            lim = s["max"] if key == "section_max" else s["min"]
            out.append(f"at {where}, the horizontal cross-section's larger size is {word} {n(lim, u)}")
    if "ranges" in r:
        what = {"size": "size", "min": "lowest", "max": "highest", "center": "bounding-box centre"}
        for key, lims in r["ranges"].items():
            for k, lim in enumerate(lims):
                if lim is None:
                    continue
                ax = AX[k] + (" (up)" if k == 1 else "")
                label = {"size": f"size along {ax}", "min": f"lowest {ax}", "max": f"highest {ax}",
                         "center": f"bounding-box centre {ax}"}[key]
                out.append(f"{label} {n(lim[0])} to {n(lim[1], u)}")
    if r.get("inside_points"):
        out.append("solid material at " + ", ".join(_pt(p, "") for p in r["inside_points"]) + (f" ({u})" if u else ""))
    if r.get("outside_points"):
        out.append("empty space (not inside the solid) at " + ", ".join(_pt(p, "") for p in r["outside_points"]) + (f" ({u})" if u else ""))
    if "skin" in r:
        s = r["skin"]
        out.append(f"every mesh skinned to a skeleton with joints {', '.join('`%s`' % j for j in s.get('joints', []))}; "
                   f"each vertex's weights sum to 1 (±{n(s.get('sum_tol', 0.01))})")
        for reg in s.get("regions", []):
            ax = AX[reg.get("axis", 1)] + (" (up)" if reg.get("axis", 1) == 1 else "")
            rng = []
            if "gt" in reg:
                rng.append(f"above {n(reg['gt'], u)}")
            if "lt" in reg:
                rng.append(f"below {n(reg['lt'], u)}")
            out.append(f"of the vertices with {ax} {' and '.join(rng)}, at least {n(reg.get('share', 0.9) * 100)}% have "
                       f"`{reg['bone']}` as their largest weight")
    return out


def checked_limits(score, units):
    """One sentence, 'Checked limits: ...'. units: 'mm' or 'm'."""
    u = units
    parts = _rules(score, u, top=True)
    for name, r in score.get("nodes", {}).items():
        if r.get("absent"):
            parts.append(f"no object named `{name}`")
            continue
        parts.append(f"`{name}`: " + ", ".join(_rules(r, u)))
    has_parts = "components" in score or any("components" in r for r in score.get("nodes", {}).values())
    note = (" A part is one connected piece: pieces that only touch or overlap count separately; pieces that share "
            "vertices or were joined by a boolean count as one.") if has_parts else ""
    return "Checked limits: " + "; ".join(parts) + "." + note
