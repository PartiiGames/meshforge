# SPDX-License-Identifier: MIT OR Apache-2.0
"""Geometry metrics for scoring: welding, components, closedness, genus, volume, sections.

Everything is computed from the exported GLB, so both tool surfaces are judged by
the same code. Units are whatever the task uses (mm for parts, m for props).
"""
from __future__ import annotations

import math


def _weld(prim, eps):
    remap, keys, pos = [], {}, []
    inv = 1.0 / eps
    for p in prim["positions"]:
        k = (round(p[0] * inv), round(p[1] * inv), round(p[2] * inv))
        i = keys.get(k)
        if i is None:
            i = len(pos)
            keys[k] = i
            pos.append(p)
        remap.append(i)
    tris, degenerate = [], 0
    for a, b, c in prim["triangles"]:
        a, b, c = remap[a], remap[b], remap[c]
        if a == b or b == c or a == c:
            degenerate += 1
            continue
        tris.append((a, b, c))
    return pos, tris, degenerate


class _DSU:
    def __init__(self, n):
        self.p = list(range(n))

    def find(self, x):
        while self.p[x] != x:
            self.p[x] = self.p[self.p[x]]
            x = self.p[x]
        return x

    def union(self, a, b):
        a, b = self.find(a), self.find(b)
        if a != b:
            self.p[a] = b


def bbox_of(prims):
    pts = [p for pr in prims for p in pr["positions"]]
    if not pts:
        return None
    mn = [min(p[k] for p in pts) for k in range(3)]
    mx = [max(p[k] for p in pts) for k in range(3)]
    return {"min": mn, "max": mx, "size": [mx[k] - mn[k] for k in range(3)]}


def analyze(prims, weld_rel=1e-6):
    """Per-component topology and volume over all primitive instances."""
    bb = bbox_of(prims)
    if bb is None:
        return {"triangles": 0, "components": [], "bbox": None, "degenerate_triangles": 0}
    diag = math.sqrt(sum(s * s for s in bb["size"])) or 1.0
    eps = max(diag * weld_rel, 1e-9)
    comps, ntris, degenerate = [], 0, 0
    for prim in prims:
        pos, tris, deg = _weld(prim, eps)
        ntris += len(prim["triangles"])
        degenerate += deg
        if not tris:
            continue
        dsu = _DSU(len(tris))
        directed = {}
        for ti, (a, b, c) in enumerate(tris):
            for e in ((a, b), (b, c), (c, a)):
                directed.setdefault(e, []).append(ti)
        for (a, b), ts in directed.items():
            for t in ts[1:]:
                dsu.union(ts[0], t)
            for t in directed.get((b, a), ()):
                dsu.union(ts[0], t)
        groups = {}
        for ti in range(len(tris)):
            groups.setdefault(dsu.find(ti), []).append(ti)
        for ts in groups.values():
            verts, und, vol, area = set(), {}, 0.0, 0.0
            dir_count = {}
            for ti in ts:
                a, b, c = tris[ti]
                verts.update((a, b, c))
                for e in ((a, b), (b, c), (c, a)):
                    dir_count[e] = dir_count.get(e, 0) + 1
                    k = (min(e), max(e))
                    und[k] = und.get(k, 0) + 1
                pa, pb, pc = pos[a], pos[b], pos[c]
                vol += (pa[0] * (pb[1] * pc[2] - pb[2] * pc[1]) - pa[1] * (pb[0] * pc[2] - pb[2] * pc[0])
                        + pa[2] * (pb[0] * pc[1] - pb[1] * pc[0])) / 6.0
                u = [pb[k] - pa[k] for k in range(3)]
                v = [pc[k] - pa[k] for k in range(3)]
                cx = (u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0])
                area += 0.5 * math.sqrt(cx[0] ** 2 + cx[1] ** 2 + cx[2] ** 2)
            boundary = sum(1 for n in und.values() if n == 1)
            nonmanifold = sum(1 for n in und.values() if n > 2)
            misoriented = sum(1 for (a, b), n in dir_count.items() if n > 1 or dir_count.get((b, a), 0) != 1)
            closed = boundary == 0 and nonmanifold == 0 and misoriented == 0
            chi = len(verts) - len(und) + len(ts)
            pts = [pos[v] for v in verts]
            comps.append({
                "mesh": prim["name"], "triangles": len(ts), "vertices": len(verts), "edges": len(und),
                "boundary_edges": boundary, "nonmanifold_edges": nonmanifold, "misoriented_edges": misoriented,
                "closed": closed, "euler": chi, "genus": (2 - chi) // 2 if closed else None,
                "volume": vol, "area": area,
                "bbox_min": [min(p[k] for p in pts) for k in range(3)],
                "bbox_max": [max(p[k] for p in pts) for k in range(3)],
            })
    return {"triangles": ntris, "components": comps, "bbox": bb, "degenerate_triangles": degenerate}


def section_extent(prims, axis_value, axis=1):
    """Horizontal extents [larger, smaller] of the cross-section at height `axis_value`."""
    pts = []
    for prim in prims:
        P = prim["positions"]
        for tri in prim["triangles"]:
            for i in range(3):
                a, b = P[tri[i]], P[tri[(i + 1) % 3]]
                da, db = a[axis] - axis_value, b[axis] - axis_value
                if (da <= 0 <= db or db <= 0 <= da) and da != db:
                    t = da / (da - db)
                    pts.append([a[k] + t * (b[k] - a[k]) for k in range(3)])
    if not pts:
        return None
    hz = [k for k in range(3) if k != axis]
    ext = [max(p[k] for p in pts) - min(p[k] for p in pts) for k in hz]
    return sorted(ext, reverse=True)


_RAY = (0.5773, 0.5779, 0.5767)   # skewed, so rays rarely graze edges of axis-aligned parts


def _ray_hits(P, tris, o):
    d = _RAY
    n = 0
    for a, b, c in tris:
        p0, p1, p2 = P[a], P[b], P[c]
        e1 = [p1[k] - p0[k] for k in range(3)]
        e2 = [p2[k] - p0[k] for k in range(3)]
        h = (d[1] * e2[2] - d[2] * e2[1], d[2] * e2[0] - d[0] * e2[2], d[0] * e2[1] - d[1] * e2[0])
        det = e1[0] * h[0] + e1[1] * h[1] + e1[2] * h[2]
        if abs(det) < 1e-15:
            continue
        f = 1.0 / det
        s = [o[k] - p0[k] for k in range(3)]
        u = f * (s[0] * h[0] + s[1] * h[1] + s[2] * h[2])
        if u < 0 or u > 1:
            continue
        q = (s[1] * e1[2] - s[2] * e1[1], s[2] * e1[0] - s[0] * e1[2], s[0] * e1[1] - s[1] * e1[0])
        v = f * (d[0] * q[0] + d[1] * q[1] + d[2] * q[2])
        if v < 0 or u + v > 1:
            continue
        if f * (e2[0] * q[0] + e2[1] * q[1] + e2[2] * q[2]) > 0:
            n += 1
    return n


def point_inside(prims, p):
    """True if p lies inside the solid of any mesh entry (ray parity per entry)."""
    return any(_ray_hits(prim["positions"], prim["triangles"], p) % 2 == 1 for prim in prims)
