# SPDX-License-Identifier: MIT OR Apache-2.0
"""Closed, outward-wound meshes in pure Python (no Blender, no meshforge), for the
multi-step tasks' starting files and the scorer's tests. Y is up. Every function returns
(positions, triangles)."""
from __future__ import annotations

import math


def _quad(a, b, c, d):
    return [(a, b, c), (a, c, d)]


def box(cx, cy, cz, sx, sy, sz):
    """Axis-aligned box centred on (cx, cy, cz)."""
    hx, hy, hz = sx / 2, sy / 2, sz / 2
    p = [(cx + x * hx, cy + y * hy, cz + z * hz) for x in (-1, 1) for y in (-1, 1) for z in (-1, 1)]
    quads = [(0, 1, 3, 2), (4, 6, 7, 5), (0, 4, 5, 1), (2, 3, 7, 6), (0, 2, 6, 4), (1, 5, 7, 3)]
    t = []
    for q in quads:
        t += _quad(*q)
    return p, t


def box_minmax(lo, hi):
    return box((lo[0] + hi[0]) / 2, (lo[1] + hi[1]) / 2, (lo[2] + hi[2]) / 2, hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2])


def revolve(profile, seg, cx=0.0, cz=0.0, phase=0.0):
    """Lathe about the vertical axis through (cx, cz). profile: [(r, y), ...] from the bottom
    centre (r = 0) round the outline to the top centre (r = 0), counter-clockwise seen with +r to
    the right (outside first going up). Points with r = 0 become single pole vertices."""
    p, rings = [], []
    for r, y in profile:
        if r == 0:
            rings.append([len(p)])
            p.append((cx, y, cz))
        else:
            ring = []
            for k in range(seg):
                a = phase + 2 * math.pi * k / seg
                ring.append(len(p))
                p.append((cx + r * math.cos(a), y, cz + r * math.sin(a)))
            rings.append(ring)
    t = []
    for i in range(len(rings) - 1):
        A, B = rings[i], rings[i + 1]
        for k in range(seg):
            k1 = (k + 1) % seg
            if len(A) == 1 and len(B) == 1:
                continue
            if len(A) == 1:
                t.append((A[0], B[k1], B[k]))
            elif len(B) == 1:
                t.append((A[k], A[k1], B[0]))
            else:
                t += [(A[k], A[k1], B[k1]), (A[k], B[k1], B[k])]
    return _orient(p, t)


def cylinder(cx, y0, cz, r, h, seg=32, phase=0.0):
    return revolve([(0, y0), (r, y0), (r, y0 + h), (0, y0 + h)], seg, cx, cz, phase)


def cup(r_out, h, wall, floor, seg=32, cx=0.0, y0=0.0, cz=0.0):
    """Open-topped round cup: one closed solid (genus 0)."""
    ri = r_out - wall
    return revolve([(0, y0), (r_out, y0), (r_out, y0 + h), (ri, y0 + h), (ri, y0 + floor), (0, y0 + floor)], seg, cx, cz)


def sphere(cx, cy, cz, r, seg=24, rings=12):
    prof = [(0, cy - r)]
    for i in range(1, rings):
        a = -math.pi / 2 + math.pi * i / rings
        prof.append((r * math.cos(a), cy + r * math.sin(a)))
    prof.append((0, cy + r))
    return revolve(prof, seg, cx, cz)


def torus_xy(cx, cy, cz, R, r, seg=32, tube=12):
    """Torus whose ring lies in the XY plane (hole along Z), e.g. a mug handle."""
    p, t = [], []
    for i in range(seg):
        u = 2 * math.pi * i / seg
        for j in range(tube):
            v = 2 * math.pi * j / tube
            d = R + r * math.cos(v)
            p.append((cx + d * math.cos(u), cy + d * math.sin(u), cz + r * math.sin(v)))
    for i in range(seg):
        for j in range(tube):
            a, b = i * tube + j, ((i + 1) % seg) * tube + j
            c, d = ((i + 1) % seg) * tube + (j + 1) % tube, i * tube + (j + 1) % tube
            t += [(a, d, c), (a, c, b)]
    return _orient(p, t)


def open_box(lo, hi, wall, floor):
    """Axis-aligned box open at the top (+Y), walls `wall` thick, floor `floor` thick: one closed
    solid (genus 0)."""
    (x0, y0, z0), (x1, y1, z1) = lo, hi
    xi0, xi1, zi0, zi1, yf = x0 + wall, x1 - wall, z0 + wall, z1 - wall, y0 + floor
    p = [(x0, y0, z0), (x1, y0, z0), (x1, y0, z1), (x0, y0, z1),        # 0-3 outer bottom
         (x0, y1, z0), (x1, y1, z0), (x1, y1, z1), (x0, y1, z1),        # 4-7 outer top
         (xi0, y1, zi0), (xi1, y1, zi0), (xi1, y1, zi1), (xi0, y1, zi1),  # 8-11 inner top
         (xi0, yf, zi0), (xi1, yf, zi0), (xi1, yf, zi1), (xi0, yf, zi1)]  # 12-15 inner floor
    t = []
    t += _quad(0, 1, 2, 3)                                   # bottom (down)
    t += _quad(0, 4, 5, 1) + _quad(1, 5, 6, 2) + _quad(2, 6, 7, 3) + _quad(3, 7, 4, 0)   # outer sides
    t += _quad(4, 8, 9, 5) + _quad(5, 9, 10, 6) + _quad(6, 10, 11, 7) + _quad(7, 11, 8, 4)  # rim (up)
    t += _quad(8, 12, 13, 9) + _quad(9, 13, 14, 10) + _quad(10, 14, 15, 11) + _quad(11, 15, 12, 8)  # inner walls
    t += _quad(12, 15, 14, 13)                               # inner floor (up)
    return _orient(p, t)


def prism_roof(x0, x1, y0, ridge_y, z0, z1):
    """Gable roof block: ridge along X at z = (z0 + z1) / 2."""
    zm = (z0 + z1) / 2
    p = [(x0, y0, z0), (x0, y0, z1), (x0, ridge_y, zm), (x1, y0, z0), (x1, y0, z1), (x1, ridge_y, zm)]
    t = [(0, 1, 2), (3, 5, 4), (0, 3, 4), (0, 4, 1), (0, 2, 5), (0, 5, 3), (1, 4, 5), (1, 5, 2)]
    return _orient(p, t)


def tube_path(path, r_out, r_in, seg=32):
    """A tube (genus 1 closed solid) along a polyline `path` with open ends; rings are
    perpendicular to the averaged tangent."""
    def sub(a, b): return [a[i] - b[i] for i in range(3)]
    def add(a, b): return [a[i] + b[i] for i in range(3)]
    def mul(a, s): return [x * s for x in a]
    def norm(a):
        n = math.sqrt(sum(x * x for x in a)); return [x / n for x in a]
    def cross(a, b): return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
    n = len(path)
    tans = []
    for i in range(n):
        if i == 0:
            tans.append(norm(sub(path[1], path[0])))
        elif i == n - 1:
            tans.append(norm(sub(path[-1], path[-2])))
        else:
            tans.append(norm(add(norm(sub(path[i], path[i - 1])), norm(sub(path[i + 1], path[i])))))
    ref = [0, 0, 1]
    p, outer, inner = [], [], []
    for i in range(n):
        u = norm(cross(tans[i], ref)) if abs(sum(a * b for a, b in zip(tans[i], ref))) < 0.99 else norm(cross(tans[i], [1, 0, 0]))
        v = cross(tans[i], u)
        o, q = [], []
        for k in range(seg):
            a = 2 * math.pi * k / seg
            d = add(mul(u, math.cos(a)), mul(v, math.sin(a)))
            o.append(len(p)); p.append(tuple(add(path[i], mul(d, r_out))))
        for k in range(seg):
            a = 2 * math.pi * k / seg
            d = add(mul(u, math.cos(a)), mul(v, math.sin(a)))
            q.append(len(p)); p.append(tuple(add(path[i], mul(d, r_in))))
        outer.append(o); inner.append(q)
    t = []
    for i in range(n - 1):
        for k in range(seg):
            k1 = (k + 1) % seg
            t += _quad(outer[i][k], outer[i][k1], outer[i + 1][k1], outer[i + 1][k])
            t += _quad(inner[i][k], inner[i + 1][k], inner[i + 1][k1], inner[i][k1])
    for k in range(seg):
        k1 = (k + 1) % seg
        t += _quad(outer[0][k], inner[0][k], inner[0][k1], outer[0][k1])
        t += _quad(outer[-1][k], outer[-1][k1], inner[-1][k1], inner[-1][k])
    return _orient(p, t)


def _signed_volume(p, t):
    v = 0.0
    for a, b, c in t:
        (x1, y1, z1), (x2, y2, z2), (x3, y3, z3) = p[a], p[b], p[c]
        v += (x1 * (y2 * z3 - y3 * z2) - x2 * (y1 * z3 - y3 * z1) + x3 * (y1 * z2 - y2 * z1)) / 6
    return v


def _orient(p, t):
    """Flip every triangle if the solid came out inside-out (consistent winding assumed)."""
    if _signed_volume(p, t) < 0:
        t = [(a, c, b) for a, b, c in t]
    return p, t


def merge(*meshes):
    """Several closed shells in one mesh (separate components)."""
    P, T = [], []
    for p, t in meshes:
        base = len(P)
        P += list(p)
        T += [(a + base, b + base, c + base) for a, b, c in t]
    return P, T


def extrude_x(profile_zy, x0, x1, fan_from=0):
    """Prism: a simple polygon in the (z, y) plane extruded along X from x0 to x1. The polygon
    is fan-triangulated from vertex `fan_from` (that vertex must see every other vertex)."""
    n = len(profile_zy)
    p = [(x0, y, z) for z, y in profile_zy] + [(x1, y, z) for z, y in profile_zy]
    t = []
    order = [(fan_from + i) % n for i in range(n)]
    for i in range(1, n - 1):
        a, b, c = order[0], order[i], order[i + 1]
        t.append((a, c, b))
        t.append((a + n, b + n, c + n))
    for i in range(n):
        j = (i + 1) % n
        t += _quad(i, j, j + n, i + n)
    return _orient(p, t)


def square_column(cx, cz, width, y0, y1, rings):
    """A square prism (faces along X/Z) with `rings` + 1 vertex rings from y0 to y1, so it can bend
    when skinned."""
    r = width / math.sqrt(2)
    prof = [(0, y0)] + [(r, y0 + (y1 - y0) * i / rings) for i in range(rings + 1)] + [(0, y1)]
    return revolve(prof, 4, cx, cz, phase=math.pi / 4)
