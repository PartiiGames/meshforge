# SPDX-License-Identifier: MIT OR Apache-2.0
#
# meshforge vs Blender benchmark: the Blender side.
#
# Clean-room note: this file is our own code. It only drives Blender as an
# external program through its public Python API (bpy / bmesh). No Blender
# source code was read or copied to write it.
#
# Run (one case per Blender process):
#   blender -b -t 4 --factory-startup --python blender_bench.py -- \
#       --cases cases.json --case extrude_faces --threads 4 --repeat 5 \
#       --out results.json [--startup-ms 812.1,799.4,801.0] [--mesh-out DIR]
#
# --mesh-out DIR writes, untimed, the last repeat's result mesh of each case to
# DIR/<case>.mfbq (format: crates/meshforge-bench/src/meshfile.rs; the .glb of
# gltf_export as DIR/<case>.glb) for bench-quality.
#
# Other modes:
#   ... -- --cases cases.json --list            print active case names, one per line
#   ... -- --machine-out machine.json           write machine/Blender info and exit
#
# --out accumulates: if the file exists, the entry for this case is replaced and
# the others are kept, so a runner can call Blender once per case.

import argparse
import datetime
import gc
import hashlib
import json
import math
import os
import platform
import socket
import statistics
import struct
import subprocess
import sys
import tempfile
import time

import bpy
import bmesh
import numpy as np

SCHEMA = "meshforge-bench-results/1"


# --------------------------------------------------------------------------
# Input generators. These are the reference definitions; README.md describes
# the same layouts in words so meshforge-bench can build identical meshes.
# Each returns (positions float64 [V,3], face_sizes int [F], corners int [sum]).
# --------------------------------------------------------------------------

def gen_grid(n, size=2.0, center=(0.0, 0.0, 0.0)):
    n = int(n)
    cx, cy, cz = center
    t = np.linspace(-size / 2.0, size / 2.0, n + 1)
    xs = cx + t
    ys = cy + t
    X, Y = np.meshgrid(xs, ys)  # Y varies along rows (j), X along columns (i)
    pos = np.empty(((n + 1) * (n + 1), 3))
    pos[:, 0] = X.ravel()
    pos[:, 1] = Y.ravel()
    pos[:, 2] = cz
    i = np.tile(np.arange(n), n)
    j = np.repeat(np.arange(n), n)
    v00 = j * (n + 1) + i
    corners = np.stack([v00, v00 + 1, v00 + 1 + (n + 1), v00 + (n + 1)], axis=1).ravel()
    sizes = np.full(n * n, 4)
    return pos, sizes, corners


def gen_grid_split(n, size=2.0, center=(0.0, 0.0, 0.0)):
    # Same faces as gen_grid, but every face owns its 4 vertices (duplicates).
    pos, sizes, corners = gen_grid(n, size, center)
    split_pos = pos[corners]
    split_corners = np.arange(len(corners))
    return split_pos, sizes, split_corners


def gen_cube(n=1, size=2.0):
    n = int(n)
    h = size / 2.0
    # Corner order: index = ix + 2*iy + 4*iz, coordinate = -h or +h.
    corner_pos = np.array([[(-h, h)[(k >> 0) & 1], (-h, h)[(k >> 1) & 1], (-h, h)[(k >> 2) & 1]]
                           for k in range(8)])
    # Faces in order -X, +X, -Y, +Y, -Z, +Z; corners counter-clockwise seen from outside.
    quads = [(0, 4, 6, 2), (1, 3, 7, 5), (0, 1, 5, 4), (2, 6, 7, 3), (0, 2, 3, 1), (4, 5, 7, 6)]
    if n == 1:
        return corner_pos, np.full(6, 4), np.array(quads).ravel()
    # n > 1: each side is an n x n bilinear grid; shared border vertices are welded
    # in first-seen order (side order above, then row-major within the side).
    index = {}
    pos = []
    corners = []

    def vid(p):
        key = tuple(np.round(p, 9))
        if key not in index:
            index[key] = len(pos)
            pos.append(p)
        return index[key]

    for a, b, c, d in quads:
        A, B, C, D = corner_pos[a], corner_pos[b], corner_pos[c], corner_pos[d]
        ids = np.empty((n + 1, n + 1), dtype=np.int64)
        for jj in range(n + 1):
            for ii in range(n + 1):
                u, v = ii / n, jj / n
                p = (1 - u) * (1 - v) * A + u * (1 - v) * B + u * v * C + (1 - u) * v * D
                ids[jj, ii] = vid(p)
        for jj in range(n):
            for ii in range(n):
                corners += [ids[jj, ii], ids[jj, ii + 1], ids[jj + 1, ii + 1], ids[jj + 1, ii]]
    return np.array(pos), np.full(6 * n * n, 4), np.array(corners)


def gen_uv_sphere(segments, rings, radius=1.0):
    s, r = int(segments), int(rings)
    k = np.arange(1, r)  # ring index 1..r-1, from north to south
    theta = np.pi * k / r
    phi = 2.0 * np.pi * np.arange(s) / s
    T, P = np.meshgrid(theta, phi, indexing="ij")
    ring = np.stack([np.sin(T) * np.cos(P), np.sin(T) * np.sin(P), np.cos(T)], axis=-1).reshape(-1, 3)
    pos = np.vstack([[0.0, 0.0, 1.0], ring, [0.0, 0.0, -1.0]]) * radius
    south = 1 + s * (r - 1)

    def rv(kk, jj):  # vertex on ring kk (1-based), segment jj (wraps)
        return 1 + (kk - 1) * s + (jj % s)

    jj = np.arange(s)
    top = np.stack([np.zeros(s, dtype=np.int64), rv(1, jj), rv(1, jj + 1)], axis=1)
    kk = np.repeat(np.arange(1, r - 1), s)
    j2 = np.tile(jj, r - 2)
    mid = np.stack([rv(kk, j2), rv(kk + 1, j2), rv(kk + 1, j2 + 1), rv(kk, j2 + 1)], axis=1)
    bot = np.stack([np.full(s, south), rv(r - 1, jj + 1), rv(r - 1, jj)], axis=1)
    sizes = np.concatenate([np.full(s, 3), np.full(len(mid), 4), np.full(s, 3)])
    corners = np.concatenate([top.ravel(), mid.ravel(), bot.ravel()])
    return pos, sizes, corners


def gen_cylinder(segments, radius, height, center=(0.0, 0.0, 0.0)):
    # Along z: bottom ring, then top ring; side quads, bottom cap, top cap.
    s = int(segments)
    phi = 2.0 * np.pi * np.arange(s) / s
    cx, cy, cz = center
    ring = np.stack([cx + radius * np.cos(phi), cy + radius * np.sin(phi)], axis=1)
    pos = np.vstack([np.column_stack([ring, np.full(s, cz - height / 2.0)]),
                     np.column_stack([ring, np.full(s, cz + height / 2.0)])])
    j = np.arange(s)
    k = (j + 1) % s
    sides = np.stack([j, k, s + k, s + j], axis=1).ravel()
    corners = np.concatenate([sides, j[::-1], s + j])
    sizes = np.concatenate([np.full(s, 4), [s, s]])
    return pos, sizes, corners


def gen_disc(rings, segments, radius=1.0, center=(0.0, 0.0, 0.0)):
    # Cloth cases: a disc in the xy plane facing +z. Vertex 0 at the centre,
    # then ring k = 1..rings at radius*k/rings, vertex j at angle 2*pi*j/s;
    # a fan [0, r1_j, r1_j+1], then quads [rk_j, rk+1_j, rk+1_j+1, rk_j+1].
    R, s = int(rings), int(segments)
    cx, cy, cz = center
    k = np.arange(1, R + 1)
    phi = 2.0 * np.pi * np.arange(s) / s
    K, P = np.meshgrid(radius * k / R, phi, indexing="ij")
    ring = np.stack([cx + K * np.cos(P), cy + K * np.sin(P), np.full(K.shape, cz)], axis=-1).reshape(-1, 3)
    pos = np.vstack([[cx, cy, cz], ring])

    def v(kk, jj):
        return 1 + (kk - 1) * s + (jj % s)

    jj = np.arange(s)
    fan = np.stack([np.zeros(s, dtype=np.int64), v(1, jj), v(1, jj + 1)], axis=1)
    kk = np.repeat(np.arange(1, R), s)
    j2 = np.tile(jj, R - 1)
    quads = np.stack([v(kk, j2), v(kk + 1, j2), v(kk + 1, j2 + 1), v(kk, j2 + 1)], axis=1)
    sizes = np.concatenate([np.full(s, 3), np.full(len(quads), 4)])
    corners = np.concatenate([fan.ravel(), quads.ravel()])
    return pos, sizes, corners


def gen_boolean_a(segments, rings, radius=1.0, **_):
    # Boolean cases: the first operand is a UV sphere.
    return gen_uv_sphere(segments, rings, radius)


def gen_boolean_b(generator, params):
    """Second operand of a boolean case (meshforge-bench builds the same)."""
    if generator == "uv_sphere_pair":
        pos, sizes, corners = gen_uv_sphere(params["segments"], params["rings"], params.get("radius", 1.0))
        return pos + np.asarray(params["offset"], dtype=float), sizes, corners
    if generator == "sphere_cylinder_grid":
        n, sp = int(params["grid_n"]), float(params["spacing"])
        all_pos, all_sizes, all_corners, off = [], [], [], 0
        for jj in range(n):
            for ii in range(n):
                c = ((ii - (n - 1) / 2.0) * sp, (jj - (n - 1) / 2.0) * sp, 0.0)
                pos, sizes, corners = gen_cylinder(params["cyl_segments"], params["cyl_radius"], params["cyl_height"], c)
                all_pos.append(pos)
                all_sizes.append(sizes)
                all_corners.append(corners + off)
                off += len(pos)
        return np.vstack(all_pos), np.concatenate(all_sizes), np.concatenate(all_corners)
    raise ValueError("generator %r has no second operand" % generator)


# Repository root: file inputs are paths relative to it.
REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def gen_obj_file(path):
    """A mesh file from the repository (positions and polygons only, OBJ
    corner order). Used for the CC0 body; read as numbers, never rendered."""
    pos, sizes, corners = [], [], []
    with open(os.path.join(REPO_ROOT, path)) as fh:
        for line in fh:
            t = line.split()
            if not t:
                continue
            if t[0] == "v":
                pos.append([float(x) for x in t[1:4]])
            elif t[0] == "f":
                idx = [int(w.split("/")[0]) for w in t[1:]]
                idx = [i - 1 if i > 0 else len(pos) + i for i in idx]
                sizes.append(len(idx))
                corners.extend(idx)
    return np.asarray(pos, dtype=float), np.asarray(sizes), np.asarray(corners)


def gen_annulus(rings, segments, r_in=0.1, r_out=0.5, center=(0.0, 0.0, 0.0)):
    """Drape rows: a flat ring (a poncho with its neck hole) in the plane
    z = center.z, facing +z. Ring k = 0..R at radius r_in + (r_out - r_in)
    k / R holds s vertices k s + j at angle 2 pi j / s; quads [k j, k+1 j,
    k+1 j+1, k j+1] (j + 1 wraps). Mirrors meshforge-bench drape.rs."""
    R, s = int(rings), int(segments)
    if R < 1 or s < 3 or not (0.0 < r_in < r_out):
        raise ValueError("annulus: rings >= 1, segments >= 3, 0 < r_in < r_out")
    cx, cy, cz = center
    pos = []
    for k in range(R + 1):
        r = r_in + (r_out - r_in) * k / R
        for j in range(s):
            ph = 2.0 * math.pi * j / s
            pos.append([cx + r * math.cos(ph), cy + r * math.sin(ph), cz])
    corners = []
    for k in range(R):
        for j in range(s):
            corners += [k * s + j, (k + 1) * s + j, (k + 1) * s + (j + 1) % s, k * s + (j + 1) % s]
    return np.asarray(pos, dtype=float), np.full(R * s, 4), np.asarray(corners)


def gen_box(size, n=1, center=(0.0, 0.0, 0.0), rotate_y_deg=0.0):
    """Drape rows: gen_cube(n, 2) scaled by size / 2 per axis, turned about
    +Y by rotate_y_deg (x' = x cos + z sin, z' = -x sin + z cos), moved to
    center (meshforge-bench drape.rs)."""
    if len(size) != 3 or min(size) <= 0.0:
        raise ValueError("box: size [x, y, z], every one > 0")
    pos, sizes, corners = gen_cube(n, 2.0)
    l = np.asarray(pos, dtype=float) * np.asarray(size, dtype=float) / 2.0
    a = math.radians(rotate_y_deg)
    sn, cs = math.sin(a), math.cos(a)
    r = np.stack([l[:, 0] * cs + l[:, 2] * sn, l[:, 1], -l[:, 0] * sn + l[:, 2] * cs], axis=1)
    return r + np.asarray(center, dtype=float), sizes, corners


def gen_obj_zup(path, offset=(0.0, 0.0, 0.0)):
    """Drape rows: a repository OBJ (Y up, like the CC0 body) turned Z up,
    (x, y, z) -> (x, -z, y), then moved by offset (meshforge-bench drape.rs).
    Used as a collider only; never rendered here."""
    pos, sizes, corners = gen_obj_file(path)
    out = np.empty_like(pos)
    out[:, 0] = pos[:, 0] + offset[0]
    out[:, 1] = -pos[:, 2] + offset[1]
    out[:, 2] = pos[:, 1] + offset[2]
    return out, sizes, corners


def scene_dir():
    """Where bench-blender/fetch_scene.py + scene_export.py put the scene
    OBJs (the same rule as meshforge-bench)."""
    return os.environ.get("MESHFORGE_SCENE_DIR") or os.path.join(REPO_ROOT, ".cache", "scenes")


_SCENES = {}


def load_scene(name):
    """A scene OBJ from bench-blender/scenes.json (written untimed by
    scene_export.py, sha256-checked against the manifest): positions,
    polygons and, per corner, the lightmap UV (`vt`, v up)."""
    if name in _SCENES:
        return _SCENES[name]
    man = json.load(open(os.path.join(REPO_ROOT, "bench-blender", "scenes.json")))
    want = man["scenes"][name]["obj_sha256"]
    path = os.path.join(scene_dir(), name + ".obj")
    data = open(path, "rb").read()
    if hashlib.sha256(data).hexdigest() != want:
        raise RuntimeError("%s: sha256 mismatch (run bench-blender/fetch_scene.py)" % path)
    pos, vts, sizes, corners, tex = [], [], [], [], []
    for line in data.decode("utf-8").splitlines():
        t = line.split()
        if not t:
            continue
        if t[0] == "v":
            pos.append([float(x) for x in t[1:4]])
        elif t[0] == "vt":
            vts.append((float(t[1]), float(t[2])))
        elif t[0] == "f":
            sizes.append(len(t) - 1)
            for w in t[1:]:
                a, b = w.split("/")[:2]
                corners.append(int(a) - 1)
                tex.append(int(b) - 1)
    uv = np.asarray(vts, dtype=np.float32)[np.asarray(tex)]
    r = (np.asarray(pos, dtype=float), np.asarray(sizes), np.asarray(corners), uv)
    _SCENES[name] = r
    return r


def gen_scene(name):
    pos, sizes, corners, _uv = load_scene(name)
    return pos, sizes, corners


def param_dir():
    """Where bench-blender/fetch_param_subset.py put the parameterization
    benchmark subset (the same rule as meshforge-bench)."""
    return os.environ.get("MESHFORGE_PARAM_DIR") or os.path.join(REPO_ROOT, ".cache", "param-subset")


def ensure_param_subset(man):
    """Fetches the parameterization subset (bench-blender/fetch_param_subset.py,
    sha256-pinned, untimed) when a file `man` lists is missing or wrong, the
    same rule as meshforge-bench; raises when it cannot."""
    d = param_dir()

    def ok(f):
        path = os.path.join(d, os.path.basename(f["member"]))
        return os.path.exists(path) and sha256_file(path) == f["sha256"]

    if all(ok(f) for f in man["files"]):
        return
    script = os.path.join(REPO_ROOT, "bench-blender", "fetch_param_subset.py")
    print("param_set: fetching the parameterization subset into %s (untimed)" % d, file=sys.stderr)
    # The system python3 first (its CA certificates), else Blender's own.
    for py in ("python3", sys.executable):
        try:
            r = subprocess.run([py, "-I", script, "--dir", d])
        except OSError:
            continue
        if r.returncode == 0 and all(ok(f) for f in man["files"]):
            return
        raise RuntimeError("param_set: %s failed (exit %s); the UV parity rows need its files in %s"
                           % (script, r.returncode, d))
    raise RuntimeError("param_set: no python to run %s" % script)


# Set by main(): the cases file and the case being run (bench_inputs_dir).
CASES_PATH = None
CURRENT_CASE = None
_INPUT_DIRS = {}


def bench_inputs_dir():
    """The directory of the input files meshforge-bench writes (weights_body,
    textured and animated GLBs, hair-card strands): $MESHFORGE_BENCH_INPUTS
    when set (bench_lib.sh), else the one `meshforge-bench --ensure-inputs`
    makes for the current case ($MESHFORGE_BENCH, else
    <repo>/target/release/meshforge-bench). Raises with the reason when
    neither works: a missing input is an error, never a skip."""
    d = os.environ.get("MESHFORGE_BENCH_INPUTS")
    if d:
        return d
    if CURRENT_CASE in _INPUT_DIRS:
        return _INPUT_DIRS[CURRENT_CASE]
    mb = os.environ.get("MESHFORGE_BENCH") or os.path.join(REPO_ROOT, "target", "release", "meshforge-bench")
    if not os.access(mb, os.X_OK):
        raise RuntimeError("MESHFORGE_BENCH_INPUTS is not set and %s is not built "
                           "(cargo build --release -p meshforge-bench), so the input files cannot be made" % mb)
    cmd = [mb, "--cases", os.path.abspath(CASES_PATH), "--case", CURRENT_CASE, "--ensure-inputs"]
    r = subprocess.run(cmd, capture_output=True, text=True)
    got = [ln.split(" ", 1)[1] for ln in r.stdout.splitlines() if ln.startswith("INPUTS_DIR ")]
    if r.returncode != 0 or not got:
        raise RuntimeError("%s failed (exit %s): %s" % (" ".join(cmd), r.returncode, (r.stderr or r.stdout)[-400:]))
    _INPUT_DIRS[CURRENT_CASE] = got[0]
    return got[0]


def bench_input_file(name):
    """bench_inputs_dir()/name; raises when the file is missing."""
    path = os.path.join(bench_inputs_dir(), name)
    if not os.path.exists(path):
        raise RuntimeError("%s not found (meshforge-bench --write-inputs or --ensure-inputs)" % path)
    return path


_PARAM_SETS = {}


def load_param_set(manifest, pins=None, udim_tiles=None, **_):
    """The UV benchmark subset (bench-blender/param_subset.json) as one mesh:
    every listed OBJ in manifest order, vertices offset so the parts stay
    separate shells. Also returns, per corner, the artist UV (OBJ `vt`, v up),
    the artist seams (interior edges whose two faces use different `vt`
    indices at either end, as sorted vertex pairs) and, with
    pins="seam_vertices", the vertices on a seam or an open boundary.
    meshforge-bench builds the same (README "UV parity inputs")."""
    key = (manifest, pins, udim_tiles)
    if key in _PARAM_SETS:
        return _PARAM_SETS[key]
    man = json.load(open(os.path.join(REPO_ROOT, manifest)))
    ensure_param_subset(man)
    pos, sizes, corners, tex, tid, cscale = [], [], [], [], [], []
    for f in man["files"]:
        path = os.path.join(param_dir(), os.path.basename(f["member"]))
        data = open(path, "rb").read()
        if hashlib.sha256(data).hexdigest() != f["sha256"]:
            raise RuntimeError("%s: sha256 mismatch (run bench-blender/fetch_param_subset.py)" % path)
        vbase = len(pos)
        cbase, fbase = len(corners), len(sizes)
        vts = []
        for line in data.decode("utf-8").splitlines():
            t = line.split()
            if not t:
                continue
            if t[0] == "v":
                pos.append([float(x) for x in t[1:4]])
            elif t[0] == "vt":
                vts.append((float(t[1]), float(t[2])))
            elif t[0] == "f":
                ws = [w.split("/") for w in t[1:]]
                sizes.append(len(ws))
                for w in ws:
                    corners.append(vbase + int(w[0]) - 1)
                    tex.append(vts[int(w[1]) - 1])
                    # vt index in its file (edges never join two files).
                    tid.append(int(w[1]))
        # Artist UV scales differ wildly between parts (unit square or
        # hundreds of units): each part's UVs are scaled by the power of two
        # nearest to sqrt(3D area / UV area) (fan triangles), exact in
        # float32, so all parts have about one texel density.
        a3 = auv = 0.0
        c = cbase
        for sz in sizes[fbase:]:
            for k in range(1, sz - 1):
                p0, p1, p2 = (pos[corners[c]], pos[corners[c + k]], pos[corners[c + k + 1]])
                e1 = [p1[i] - p0[i] for i in range(3)]
                e2 = [p2[i] - p0[i] for i in range(3)]
                cr = (e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2],
                      e1[0] * e2[1] - e1[1] * e2[0])
                a3 += 0.5 * math.sqrt(cr[0] ** 2 + cr[1] ** 2 + cr[2] ** 2)
                t0, t1, t2 = tex[c], tex[c + k], tex[c + k + 1]
                auv += 0.5 * abs((t1[0] - t0[0]) * (t2[1] - t0[1]) - (t2[0] - t0[0]) * (t1[1] - t0[1]))
            c += sz
        e = int(round(0.5 * math.log2(a3 / auv))) if a3 > 0.0 and auv > 0.0 else 0
        cscale.extend([2.0 ** e] * (len(corners) - cbase))
    # Directed edge -> its two corners.
    first = 0
    directed = {}
    for sz in sizes:
        for k in range(sz):
            a, b = corners[first + k], corners[first + (k + 1) % sz]
            directed[(a, b)] = (first + k, first + (k + 1) % sz)
        first += sz
    seams, boundary = set(), set()
    for (a, b), (ca, cb) in directed.items():
        r = directed.get((b, a))
        if r is None:
            boundary.add((min(a, b), max(a, b)))
            continue
        if a > b:
            continue
        # A seam: the faces on the two sides use different vt entries at
        # either end.
        if tid[ca] != tid[r[1]] or tid[cb] != tid[r[0]]:
            seams.add((a, b))
    seams = sorted(seams)
    pinv = []
    if pins == "seam_vertices":
        pinv = sorted({v for e in seams for v in e} | {v for e in boundary for v in e})
    elif pins is not None:
        raise ValueError("unknown pins rule %r" % pins)
    uv = np.asarray(tex, dtype=np.float32) * np.asarray(cscale, dtype=np.float32)[:, None]
    if udim_tiles:
        # Islands (faces joined across interior non-seam edges), numbered by
        # their first face; island k is shrunk by a power of two until its
        # bounding box is at most 0.9 tiles across, and moved so the box's
        # centre is the centre of tile k % udim_tiles (one float64
        # expression per corner rounded to float32, as meshforge-bench).
        nf = len(sizes)
        face_of = np.repeat(np.arange(nf), sizes)
        parent = list(range(nf))

        def find(x):
            while parent[x] != x:
                parent[x] = parent[parent[x]]
                x = parent[x]
            return x
        seamset = set(seams)
        for (a, b), (ca, _cb) in directed.items():
            r = directed.get((b, a))
            if r is None or a > b or (a, b) in seamset:
                continue
            x, y = find(int(face_of[ca])), find(int(face_of[r[0]]))
            if x != y:
                parent[max(x, y)] = min(x, y)
        roots = [find(f) for f in range(nf)]
        order = {r: k for k, r in enumerate(sorted(set(roots)))}
        island = np.asarray([order[roots[int(f)]] for f in face_of])
        for k in range(len(order)):
            sel = island == k
            p = uv[sel].astype(np.float64)
            lo, hi = p.min(axis=0), p.max(axis=0)
            c = 0.5 * (lo + hi)
            ext = max(hi[0] - lo[0], hi[1] - lo[1])
            s = 1.0
            while ext * s > 0.9:
                s *= 0.5
            t = np.asarray([(k % int(udim_tiles)) + 0.5, 0.5])
            uv[sel] = ((p - c) * s + t).astype(np.float32)
    out = (np.asarray(pos, dtype=float), np.asarray(sizes), np.asarray(corners),
           {"uv": uv, "seams": seams, "pin_vertices": pinv})
    _PARAM_SETS[key] = out
    return out


def gen_param_set(manifest, pins=None, udim_tiles=None, **_):
    pos, sizes, corners, _extras = load_param_set(manifest, pins, udim_tiles)
    return pos, sizes, corners


def room_rects(n):
    """The `room` generator's rectangles (origin, a, b, na, nb); quad normal
    = a x b (into the room for the shell, out of the box). 4 x 4 x 3, -y open."""
    n = int(n)
    m = max(1, n // 4)
    return [
        ((-2.0, -2.0, 0.0), (4.0, 0.0, 0.0), (0.0, 4.0, 0.0), n, n),
        ((-2.0, -2.0, 3.0), (0.0, 4.0, 0.0), (4.0, 0.0, 0.0), n, n),
        ((-2.0, 2.0, 0.0), (4.0, 0.0, 0.0), (0.0, 0.0, 3.0), n, n),
        ((-2.0, -2.0, 0.0), (0.0, 4.0, 0.0), (0.0, 0.0, 3.0), n, n),
        ((2.0, -2.0, 0.0), (0.0, 0.0, 3.0), (0.0, 4.0, 0.0), n, n),
        ((0.1, -0.1, 1.0), (1.0, 0.0, 0.0), (0.0, 1.0, 0.0), m, m),
        ((0.1, -0.1, 0.0), (1.0, 0.0, 0.0), (0.0, 0.0, 1.0), m, m),
        ((1.1, 0.9, 0.0), (-1.0, 0.0, 0.0), (0.0, 0.0, 1.0), m, m),
        ((0.1, 0.9, 0.0), (0.0, -1.0, 0.0), (0.0, 0.0, 1.0), m, m),
        ((1.1, -0.1, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0), m, m),
    ]


def gen_terrain(n, size=2.0, amp=0.3, detail=0.0):
    """grid n x n of side `size` (gen_grid's vertex order), z = terrain height:
    smooth hills of amplitude `amp` plus fine ripples of amplitude `detail`."""
    pos, sizes, corners = gen_grid(n, size)
    x, y = pos[:, 0], pos[:, 1]
    pos[:, 2] = amp * (np.sin(3.0 * x + 0.5) * np.cos(2.5 * y)
                       + 0.5 * np.sin(7.0 * x) * np.sin(6.0 * y + 1.0)
                       + 0.25 * np.cos(11.0 * x - 9.0 * y))
    if detail:
        pos[:, 2] += detail * (np.sin(40.0 * x) * np.sin(37.0 * y) + 0.5 * np.sin(90.0 * x + 60.0 * y))
    return pos, sizes, corners


def gen_torus_grid(n, m, major_radius=1.0, minor_radius=0.3):
    """(n+1) x (m+1) vertex grid wrapped onto a torus around z, seams open
    (duplicate vertices); vertex j*(n+1)+i at u = 2 pi i/n, v = 2 pi j/m."""
    n, m = int(n), int(m)
    i = np.tile(np.arange(n + 1), m + 1)
    j = np.repeat(np.arange(m + 1), n + 1)
    u = 2.0 * np.pi * i / n
    v = 2.0 * np.pi * j / m
    rr = major_radius + minor_radius * np.cos(v)
    pos = np.stack([rr * np.cos(u), rr * np.sin(u), minor_radius * np.sin(v)], axis=1)
    ii = np.tile(np.arange(n), m)
    jj = np.repeat(np.arange(m), n)
    v00 = jj * (n + 1) + ii
    corners = np.stack([v00, v00 + 1, v00 + 1 + (n + 1), v00 + (n + 1)], axis=1).ravel()
    return pos, np.full(n * m, 4), corners


def gen_room(n, pad=0.1):
    """Room shell + box as quads (per rectangle: vertex j*(na+1)+i along a
    then b; quads [v, v+1, v+1+w, v+w])."""
    pos, corners = [], []
    for o, a, b, na, nb in room_rects(n):
        base = len(pos)
        for j in range(nb + 1):
            for i in range(na + 1):
                s_, t_ = i / na, j / nb
                pos.append([o[k] + a[k] * s_ + b[k] * t_ for k in range(3)])
        w = na + 1
        for j in range(nb):
            for i in range(na):
                v = base + j * w + i
                corners += [v, v + 1, v + 1 + w, v + w]
    return np.array(pos), np.full(len(corners) // 4, 4), np.array(corners)


GENERATORS = {
    "param_set": gen_param_set,
    "obj_file": gen_obj_file,
    "obj_zup": lambda **k: gen_obj_zup(**k),
    "annulus": lambda **k: gen_annulus(**k),
    "box": lambda **k: gen_box(**k),
    "scene": gen_scene,
    "grid": gen_grid,
    "grid_split": gen_grid_split,
    "disc": gen_disc,
    "terrain": gen_terrain,
    "torus_grid": gen_torus_grid,
    "room": gen_room,
    "cube": gen_cube,
    "uv_sphere": gen_uv_sphere,
    "uv_sphere_pair": gen_boolean_a,
    "sphere_cylinder_grid": gen_boolean_a,
    "none": lambda: gen_none(),
    # Hair: the strands are built by the op (HairRibbons), untimed.
    "strands_ball": lambda **k: gen_none(),
    "cylinder": lambda **k: gen_cylinder_input(**k),
    "stl_file": lambda **k: gen_stl_file(**k),
    "pbr_glb": lambda **k: gen_pbr_glb(**k),
    "anim_glb": lambda **k: gen_anim_glb(**k),
}


def build_mesh(name, pos, sizes, corners):
    me = bpy.data.meshes.new(name)
    me.vertices.add(len(pos))
    me.vertices.foreach_set("co", np.asarray(pos, dtype=np.float32).ravel())
    me.loops.add(len(corners))
    me.loops.foreach_set("vertex_index", np.asarray(corners, dtype=np.int32))
    me.polygons.add(len(sizes))
    starts = np.zeros(len(sizes), dtype=np.int32)
    starts[1:] = np.cumsum(sizes)[:-1]
    me.polygons.foreach_set("loop_start", starts)
    me.update(calc_edges=True)
    if me.validate(verbose=False):
        raise RuntimeError("generated mesh %s failed validation" % name)
    return me


def mesh_counts(me):
    return {"verts": len(me.vertices), "edges": len(me.edges), "faces": len(me.polygons)}


def bm_counts(bm):
    return {"verts": len(bm.verts), "edges": len(bm.edges), "faces": len(bm.faces)}


def new_object(name, me):
    obj = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(obj)
    for o in bpy.context.scene.objects:
        if o is not None and o is not obj:
            o.select_set(False)
    obj.select_set(True)
    bpy.context.view_layer.objects.active = obj
    return obj


def remove_object(obj):
    me = obj.data
    bpy.data.objects.remove(obj, do_unlink=True)
    if me is not None and me.users == 0:
        if isinstance(me, bpy.types.Mesh):
            bpy.data.meshes.remove(me)
        elif isinstance(me, bpy.types.Curve):
            bpy.data.curves.remove(me)


# --------------------------------------------------------------------------
# Result-mesh file (.mfbq) for the quality check, written untimed after the
# last repeat. Format: crates/meshforge-bench/src/meshfile.rs.
# --------------------------------------------------------------------------

MFBQ_NORMALS, MFBQ_UVS, MFBQ_NO_POSITIONS, MFBQ_CORNER_NORMALS = 1, 2, 4, 8


def write_meshfile(path, me, normals=False, uvs=False, positions=True, corner_normals=False):
    """Writes Blender mesh `me` as polygons (corners in polygon order).
    normals: Blender's own vertex normals. uvs: the active UV layer, stored
    v-down (glTF convention, as meshforge stores them). positions=False: only
    topology and corner data (UV cases; the geometry is the input's).
    corner_normals: Mesh.corner_normals, polygon by polygon (normals rows)."""
    nv, nf, nc = len(me.vertices), len(me.polygons), len(me.loops)
    sizes = np.empty(nf, dtype=np.int32)
    starts = np.empty(nf, dtype=np.int32)
    me.polygons.foreach_get("loop_total", sizes)
    me.polygons.foreach_get("loop_start", starts)
    # Loop index of each corner, polygon by polygon.
    first = np.zeros(nf, dtype=np.int64)
    first[1:] = np.cumsum(sizes)[:-1]
    order = np.repeat(starts.astype(np.int64) - first, sizes) + np.arange(int(sizes.sum()))
    loop_v = np.empty(nc, dtype=np.int32)
    me.loops.foreach_get("vertex_index", loop_v)
    flags = 0
    chunks = []
    if positions:
        co = np.empty(nv * 3, dtype=np.float32)
        me.vertices.foreach_get("co", co)
        chunks.append(co)
    else:
        flags |= MFBQ_NO_POSITIONS
        nv = 0
    chunks += [sizes.astype("<u4"), loop_v[order].astype("<u4")]
    if normals and positions:
        n = np.empty(len(me.vertices) * 3, dtype=np.float32)
        me.vertex_normals.foreach_get("vector", n)
        chunks.append(n)
        flags |= MFBQ_NORMALS
    if uvs:
        layer = me.uv_layers.active
        if layer is None:
            raise RuntimeError("no UV layer to write")
        uv = np.empty(nc * 2, dtype=np.float32)
        layer.data.foreach_get("uv", uv)
        uv = uv.reshape(-1, 2)[order]
        uv[:, 1] = 1.0 - uv[:, 1]
        chunks.append(uv.ravel())
        flags |= MFBQ_UVS
    if corner_normals:
        cn = np.empty(nc * 3, dtype=np.float32)
        me.corner_normals.foreach_get("vector", cn)
        chunks.append(cn.reshape(-1, 3)[order].ravel())
        flags |= MFBQ_CORNER_NORMALS
    with open(path, "wb") as f:
        f.write(b"MFBQ" + struct.pack("<5I", 1, nv, nf, int(sizes.sum()), flags))
        for c in chunks:
            f.write(np.ascontiguousarray(c).astype("<f4" if c.dtype.kind == "f" else "<u4").tobytes())


def write_bm(path, bm):
    me = bpy.data.meshes.new("mfbq_dump")
    bm.to_mesh(me)
    write_meshfile(path, me)
    bpy.data.meshes.remove(me)


# --------------------------------------------------------------------------
# Ops. Each op is a class with:
#   impl         : the Blender API actually timed (documented in README)
#   prepare(i)   : untimed, builds fresh state for repeat i
#   run()        : timed
#   finish()     : untimed, returns output counts and frees state
#   dump(path)   : untimed, optional: before finish() of the last repeat,
#                  writes the result mesh (write_meshfile) for bench-quality
# --------------------------------------------------------------------------

class ZeroOnAPatch:
    """The zero-effect call of an operator that needs something to work on:
    the same call on a small separate part (`patch`) added to the mesh,
    only that part selected (both untimed)."""

    zero_what = "the same call on a separate patch of 4 quads in the same mesh"
    zero_result = None
    zero_touched = None

    def patch(self, bm):
        """A 2 x 2 quad patch off the surface; selects what `run` works on."""
        v = [bm.verts.new((9.0 + 0.1 * (k % 3), 9.0 + 0.1 * (k // 3), 0.0)) for k in range(9)]
        for a in (0, 1, 3, 4):
            f = bm.faces.new((v[a], v[a + 1], v[a + 4], v[a + 3]))
            f.select_set(True)
            for layer in bm.loops.layers.uv.values():
                for c in f.loops:
                    c[layer].uv = (c.vert.co.x - 8.8, c.vert.co.y - 8.8)

    def prepare_zero(self, i):
        self.prepare(i)
        bpy.ops.mesh.select_all(action="DESELECT")
        me = self.obj.data
        bm = bmesh.from_edit_mesh(me)
        self.patch(bm)
        bmesh.update_edit_mesh(me)

    def zero(self):
        self.zero_result = self.run()

    def finish_zero(self):
        bpy.ops.object.mode_set(mode="OBJECT")
        remove_object(self.obj)


def active_uvs(me, loops):
    """The first `loops` corners' UVs of the active layer (zeros without)."""
    if me.uv_layers.active is None:
        return np.zeros(loops * 2, dtype=np.float32)
    uv = np.empty(len(me.loops) * 2, dtype=np.float32)
    me.uv_layers.active.data.foreach_get("uv", uv)
    return uv[:loops * 2]


class ExtrudeFaces:
    impl = ("bmesh.ops.extrude_face_region + bmesh.ops.delete(original faces) + bmesh.ops.translate"
            " (what Extrude Faces Along Normals does, via bmesh)")

    def __init__(self, base, case):
        p = case["op_params"]
        fs = p["face_set"]
        if fs["rule"] != "block":
            raise ValueError("unsupported face_set rule %r" % fs["rule"])
        n = case["input"]["params"]["n"]
        self.face_ids = [j * n + i for j in range(fs["j_min"], fs["j_max"])
                         for i in range(fs["i_min"], fs["i_max"])]
        self.dist = float(p["distance"])
        self.base = base

    def prepare(self, i):
        self.bm = bmesh.new()
        self.bm.from_mesh(self.base)
        self.bm.faces.ensure_lookup_table()
        self.faces = [self.bm.faces[k] for k in self.face_ids]
        # The input grid is planar, so every selected face has the same normal;
        # moving along it equals Blender's "Extrude Faces Along Normals" here.
        nrm = self.faces[0].normal
        self.vec = (nrm.x * self.dist, nrm.y * self.dist, nrm.z * self.dist)

    def run(self):
        ret = bmesh.ops.extrude_face_region(self.bm, geom=self.faces, use_keep_orig=False)
        # extrude_face_region leaves the original faces in place; the edit-mode
        # operator removes them, so we do too (their interior verts/edges go with them).
        bmesh.ops.delete(self.bm, geom=self.faces, context="FACES")
        verts = [e for e in ret["geom"] if isinstance(e, bmesh.types.BMVert)]
        bmesh.ops.translate(self.bm, vec=self.vec, verts=verts)

    def dump(self, path):
        write_bm(path, self.bm)

    def finish(self):
        c = bm_counts(self.bm)
        self.bm.free()
        return c, {}


class ExtrudeFacesEditMode(ZeroOnAPatch):
    impl = "bpy.ops.mesh.extrude_region_shrink_fatten (edit mode)"

    def __init__(self, base, case):
        self.inner = ExtrudeFaces(base, case)
        self.base = base

    def prepare(self, i):
        self.obj = new_object("extrude", self.base.copy())
        bpy.ops.object.mode_set(mode="EDIT")
        bpy.ops.mesh.select_mode(type="FACE")
        bpy.ops.mesh.select_all(action="DESELECT")
        bm = bmesh.from_edit_mesh(self.obj.data)
        bm.faces.ensure_lookup_table()
        for k in self.inner.face_ids:
            bm.faces[k].select_set(True)
        bm.select_flush_mode()
        bmesh.update_edit_mesh(self.obj.data)

    def run(self):
        return bpy.ops.mesh.extrude_region_shrink_fatten(
            TRANSFORM_OT_shrink_fatten={"value": self.inner.dist, "use_even_offset": False})

    def dump(self, path):
        bpy.ops.object.mode_set(mode="OBJECT")
        write_meshfile(path, self.obj.data)

    def finish(self):
        bpy.ops.object.mode_set(mode="OBJECT")
        c = mesh_counts(self.obj.data)
        remove_object(self.obj)
        return c, {}


class ModifierApply:
    """Shared by subdivide_cc and mirror: add a modifier (untimed), apply it (timed)."""
    impl = None

    def __init__(self, base, case):
        self.base = base
        self.case = case

    def setup_modifier(self, obj):
        raise NotImplementedError

    def prepare(self, i):
        self.obj = new_object("mod", self.base.copy())
        self.mod = self.setup_modifier(self.obj)

    def run(self):
        bpy.ops.object.modifier_apply(modifier=self.mod.name)

    def dump(self, path):
        write_meshfile(path, self.obj.data)

    def finish(self):
        c = mesh_counts(self.obj.data)
        remove_object(self.obj)
        return c, {}


class SubdivideCC(ModifierApply):
    impl = "Subdivision Surface modifier (Catmull-Clark, use_limit_surface=False) + bpy.ops.object.modifier_apply"

    def setup_modifier(self, obj):
        p = self.case["op_params"]
        m = obj.modifiers.new("subsurf", "SUBSURF")
        m.subdivision_type = "CATMULL_CLARK"
        m.levels = int(p["levels"])
        m.render_levels = int(p["levels"])
        m.use_limit_surface = bool(p.get("limit_surface", False))
        m.use_creases = False
        m.use_custom_normals = False
        return m


class Mirror(ModifierApply):
    impl = "Mirror modifier (axis X, merge on) + bpy.ops.object.modifier_apply"

    def setup_modifier(self, obj):
        p = self.case["op_params"]
        if p["axis"] != "x" or any(p["plane_origin"]):
            raise ValueError("only x mirror about the origin is supported")
        m = obj.modifiers.new("mirror", "MIRROR")
        m.use_axis = (True, False, False)
        m.use_bisect_axis = (False, False, False)
        m.use_mirror_merge = bool(p["merge"])
        m.merge_threshold = float(p["merge_distance"])
        m.use_clip = False
        return m


class Decimate(ModifierApply):
    impl = ("Decimate modifier (Collapse, use_collapse_triangulate=True, no symmetry)"
            " + bpy.ops.object.modifier_apply")

    def setup_modifier(self, obj):
        p = self.case["op_params"]
        if p.get("method", "collapse") != "collapse":
            raise ValueError("only method = collapse is supported")
        m = obj.modifiers.new("decimate", "DECIMATE")
        m.decimate_type = "COLLAPSE"
        m.ratio = float(p["ratio"])
        # Keep the result triangulated (meshforge outputs triangles), so
        # face counts compare triangle for triangle.
        m.use_collapse_triangulate = bool(p.get("triangulate", True))
        m.use_symmetry = False
        return m


class Bevel(ModifierApply):
    impl = "Bevel modifier (edges, limit method ANGLE, offset width) + bpy.ops.object.modifier_apply"

    def setup_modifier(self, obj):
        p = self.case["op_params"]
        es = p["edge_set"]
        if p.get("target", "edges") != "edges" or es.get("rule") != "sharper_than_deg":
            raise ValueError("only target=edges with edge_set.rule=sharper_than_deg is supported")
        m = obj.modifiers.new("bevel", "BEVEL")
        m.affect = "EDGES"
        m.offset_type = "OFFSET"
        m.width = float(p["offset"])
        m.segments = int(p["segments"])
        m.profile = float(p.get("profile", 0.5))
        m.limit_method = "ANGLE"
        m.angle_limit = math.radians(float(es["deg"]))
        m.use_clamp_overlap = bool(p.get("clamp", True))
        m.harden_normals = False
        return m


class MergeByDistance:
    impl = "bmesh.ops.remove_doubles (same op as Mesh > Clean Up > Merge by Distance)"

    def __init__(self, base, case):
        self.base = base
        self.dist = float(case["op_params"]["distance"])

    def prepare(self, i):
        self.bm = bmesh.new()
        self.bm.from_mesh(self.base)

    def run(self):
        bmesh.ops.remove_doubles(self.bm, verts=self.bm.verts, dist=self.dist)

    zero_what = "the same call given only the 9 vertices of a separate patch in the same mesh (none merge)"

    def prepare_zero(self, i):
        self.prepare(i)
        self.few = [self.bm.verts.new((9.0 + 0.1 * (k % 3), 9.0 + 0.1 * (k // 3), 0.0)) for k in range(9)]

    def zero(self):
        bmesh.ops.remove_doubles(self.bm, verts=self.few, dist=self.dist)

    def finish_zero(self):
        self.few = None
        self.bm.free()

    def dump(self, path):
        write_bm(path, self.bm)

    def finish(self):
        c = bm_counts(self.bm)
        self.bm.free()
        return c, {}


class VertexNormals:
    impl = "Mesh.vertex_normals (Mesh normals cache, recomputed after a positions change)"

    def __init__(self, base, case):
        self.base = base

    def prepare(self, i):
        # Touch one position through RNA; this tags positions changed and drops
        # the cached face/vertex normals, so run() recomputes all of them.
        v = self.base.vertices[0]
        v.co = v.co
        self.base.update()

    def run(self):
        self.base.vertex_normals[0].vector

    def dump(self, path):
        write_meshfile(path, self.base, normals=True)

    def finish(self):
        return mesh_counts(self.base), {}


class GltfExport:
    impl = "bpy.ops.export_scene.gltf (bundled glTF 2.0 add-on, GLB)"

    def __init__(self, base, case):
        self.base = base
        self.p = case["op_params"]
        self.obj = new_object("gltf_grid", base)
        self.tmpdir = tempfile.mkdtemp(prefix="meshforge-bench-")
        self.path = os.path.join(self.tmpdir, "out.glb")
        wanted = {
            "filepath": self.path,
            "export_format": "GLB",
            "use_selection": False,
            "export_apply": False,
            "export_normals": bool(self.p["normals"]),
            "export_texcoords": bool(self.p["uvs"]),
            "export_materials": "EXPORT" if self.p["materials"] else "NONE",
            "export_yup": bool(self.p["y_up"]),
            "export_draco_mesh_compression_enable": False,
            "export_animations": False,
            "export_skins": False,
            "export_morph": False,
            "export_cameras": False,
            "export_lights": False,
            "export_extras": False,
            "export_tangents": False,
            "export_attributes": False,
            "export_vertex_color": "NONE",
        }
        props = bpy.ops.export_scene.gltf.get_rna_type().properties.keys()
        self.kwargs = {k: v for k, v in wanted.items() if k in props}
        self.skipped_kwargs = sorted(set(wanted) - set(self.kwargs))

    def prepare(self, i):
        if os.path.exists(self.path):
            os.remove(self.path)

    def run(self):
        bpy.ops.export_scene.gltf(**self.kwargs)

    def dump(self, path):
        import shutil
        write_meshfile(path, self.base)
        shutil.copyfile(self.path, path[:-len(".mfbq")] + ".glb")

    def finish(self):
        extra = {"glb_bytes": os.path.getsize(self.path)}
        extra.update(glb_summary(self.path))
        if self.skipped_kwargs:
            extra["exporter_kwargs_not_available"] = self.skipped_kwargs
        os.remove(self.path)
        return mesh_counts(self.base), extra

    def close(self):
        try:
            os.rmdir(self.tmpdir)
        except OSError:
            pass


class UvSmartProject(ZeroOnAPatch):
    """uv_unwrap_pack, default impl: Smart UV Project (charts, flattening by
    projection and packing in one operator)."""
    impl = "bpy.ops.uv.smart_project (angle_limit 66 deg, margin_method FRACTION) in edit mode"

    def __init__(self, base, case):
        self.base = base
        op = case["op_params"]
        self.margin = float(op.get("margin", 0.001))
        self.angle_limit = float(op.get("angle_limit_deg", 66.0))
        self.area_weight = float(op.get("area_weight", 0.0))
        if type(self) is UvSmartProject:
            self.impl = ("bpy.ops.uv.smart_project (angle_limit %g deg, area_weight %g, margin_method "
                         "FRACTION) in edit mode" % (self.angle_limit, self.area_weight))

    def _filtered(self, op, **kw):
        props = op.get_rna_type().properties.keys()
        return {k: v for k, v in kw.items() if k in props}

    def _smart(self):
        return bpy.ops.uv.smart_project(**self._filtered(
            bpy.ops.uv.smart_project, angle_limit=math.radians(self.angle_limit), margin_method="FRACTION",
            island_margin=self.margin, area_weight=self.area_weight, correct_aspect=True,
            scale_to_bounds=False))

    def prepare(self, i):
        self.obj = new_object("uv", self.base.copy())
        bpy.ops.object.mode_set(mode="EDIT")
        bpy.ops.mesh.select_mode(type="FACE")
        bpy.ops.mesh.select_all(action="SELECT")

    def run(self):
        return self._smart()

    def prepare_zero(self, i):
        super().prepare_zero(i)
        me = self.obj.data
        bpy.ops.object.mode_set(mode="OBJECT")
        self.own = len(self.base.loops)
        self.before = active_uvs(me, self.own)
        # (No uv.select_all here: it selects the mesh's own faces again.)
        bpy.ops.object.mode_set(mode="EDIT")

    def finish_zero(self):
        bpy.ops.object.mode_set(mode="OBJECT")
        moved = active_uvs(self.obj.data, self.own) != self.before
        self.zero_touched = int(moved.any() and moved.reshape(-1, 2).any(axis=1).sum())
        remove_object(self.obj)

    def dump(self, path):
        bpy.ops.object.mode_set(mode="OBJECT")
        write_meshfile(path, self.obj.data, uvs=True, positions=False)

    def finish(self):
        bpy.ops.object.mode_set(mode="OBJECT")
        c = mesh_counts(self.obj.data)
        remove_object(self.obj)
        return c, {}


class UvAngleBased(UvSmartProject):
    """uv_unwrap_pack, --impl angle_based: seams from the Smart UV Project
    islands (untimed), then Unwrap (Angle Based) + Pack Islands (timed)."""
    impl = ("bpy.ops.uv.unwrap(method='ANGLE_BASED') + bpy.ops.uv.pack_islands "
            "(seams from smart_project islands, untimed)")

    def prepare(self, i):
        super().prepare(i)
        self._smart()
        bpy.ops.uv.select_all(action="SELECT")
        bpy.ops.uv.seams_from_islands()
        bpy.ops.mesh.select_all(action="SELECT")

    def run(self):
        bpy.ops.uv.unwrap(**self._filtered(bpy.ops.uv.unwrap, method="ANGLE_BASED", fill_holes=True,
                                           correct_aspect=True, margin_method="FRACTION", margin=self.margin))
        bpy.ops.uv.select_all(action="SELECT")
        bpy.ops.uv.pack_islands(**self._filtered(bpy.ops.uv.pack_islands, rotate=True, scale=True,
                                                 margin_method="FRACTION", margin=self.margin))


def apply_param_extras(me, case):
    """UV layer (artist UVs), marked seams and, when the input names a pins
    rule, pinned UVs on the base mesh of a param_set case (untimed)."""
    p = case["input"]["params"]
    _pos, _sizes, corners, x = load_param_set(p["manifest"], p.get("pins"), p.get("udim_tiles"))
    layer = me.uv_layers.new(name="UVMap")
    me.uv_layers.active = layer
    # Loops are in polygon order (build_mesh), so loop i is corner i.
    layer.data.foreach_set("uv", x["uv"].ravel())
    ev = np.empty(len(me.edges) * 2, dtype=np.int32)
    me.edges.foreach_get("vertices", ev)
    index = {}
    for i in range(len(me.edges)):
        a, b = int(ev[2 * i]), int(ev[2 * i + 1])
        index[(min(a, b), max(a, b))] = i
    seam = np.zeros(len(me.edges), dtype=bool)
    for e in x["seams"]:
        seam[index[e]] = True
    me.edges.foreach_set("use_seam", seam)
    if x["pin_vertices"]:
        pinned = np.zeros(int(corners.max()) + 1, dtype=bool)
        pinned[np.asarray(x["pin_vertices"])] = True
        # The pin layer exists only once something is pinned (a boolean
        # corner attribute named ".pn.<layer>").
        if len(layer.pin) == 0:
            me.attributes.new(".pn." + layer.name, "BOOLEAN", "CORNER")
        layer.pin.foreach_set("value", pinned[np.asarray(corners)])
    me.update()


class UvSeamsUnwrap(UvSmartProject):
    """uv_seams_unwrap / uv_pin_reunwrap: Unwrap with the artist seams marked
    (and pins set, for uv_pin_reunwrap), timed alone in edit mode with every
    face selected. op_params.method: conformal or minimum_stretch."""

    def __init__(self, base, case):
        super().__init__(base, case)
        apply_param_extras(base, case)
        op = case["op_params"]
        self.method = {"conformal": "CONFORMAL", "minimum_stretch": "MINIMUM_STRETCH",
                       "angle_based": "ANGLE_BASED"}[op.get("method", "conformal")]
        self.iterations = int(op.get("iterations", 10))
        self.impl = ("bpy.ops.uv.unwrap(method='%s'%s, fill_holes, margin_method FRACTION) in edit mode, "
                     "artist seams marked%s" % (self.method,
                                                ", iterations %d" % self.iterations
                                                if self.method == "MINIMUM_STRETCH" else "",
                                                ", seam/boundary vertices pinned"
                                                if case["input"]["params"].get("pins") else ""))

    def run(self):
        return bpy.ops.uv.unwrap(**self._filtered(bpy.ops.uv.unwrap, method=self.method, fill_holes=True,
                                           correct_aspect=True, margin_method="FRACTION",
                                           margin=self.margin, iterations=self.iterations))


class UvMinimizeStretch(UvSmartProject):
    """uv_relax: Minimize Stretch on the artist UVs (every face and UV
    selected), timed alone in edit mode."""

    def __init__(self, base, case):
        super().__init__(base, case)
        apply_param_extras(base, case)
        self.iterations = int(case["op_params"].get("iterations", 20))
        self.impl = ("bpy.ops.uv.minimize_stretch(iterations=%d, blend 0, fill_holes) in edit mode, "
                     "all UVs selected" % self.iterations)

    def prepare(self, i):
        super().prepare(i)
        bpy.ops.uv.select_all(action="SELECT")

    def run(self):
        return bpy.ops.uv.minimize_stretch(**self._filtered(bpy.ops.uv.minimize_stretch, fill_holes=True,
                                                     blend=0.0, iterations=self.iterations))


class UvLightmapPack(UvSmartProject):
    """uv_lightmap_pack: Lightmap Pack on every face (into a new, empty UV
    layer; the param_set's artist UVs are not added), timed alone in edit
    mode. op_params.blender_margin_div: Blender's own margin setting."""

    def __init__(self, base, case):
        super().__init__(base, case)
        layer = base.uv_layers.new(name="Lightmap")
        base.uv_layers.active = layer
        op = case["op_params"]
        self.margin_div = float(op.get("blender_margin_div", 0.1))
        self.box_div = int(op.get("blender_box_div", 12))
        self.impl = ("bpy.ops.uv.lightmap_pack(PREF_CONTEXT='ALL_FACES', PREF_PACK_IN_ONE, "
                     "PREF_BOX_DIV=%d, PREF_MARGIN_DIV=%g) in edit mode" % (self.box_div, self.margin_div))

    def run(self, context="ALL_FACES"):
        return bpy.ops.uv.lightmap_pack(**self._filtered(
            bpy.ops.uv.lightmap_pack, PREF_CONTEXT=context, PREF_PACK_IN_ONE=True,
            PREF_NEW_UVLAYER=False, PREF_BOX_DIV=self.box_div, PREF_MARGIN_DIV=self.margin_div))

    zero_what = "the same call with PREF_CONTEXT='SEL_FACES' (it packs ALL_FACES whatever is selected) on a separate patch of 4 quads"

    def zero(self):
        self.zero_result = self.run("SEL_FACES")


class UvAlignRotation(UvSmartProject):
    """uv_align_rotation: Align Rotation (method AUTO) of every island of
    the artist UVs, timed alone in edit mode with every face and UV
    selected."""

    def __init__(self, base, case):
        super().__init__(base, case)
        apply_param_extras(base, case)
        self.impl = "bpy.ops.uv.align_rotation(method='AUTO') in edit mode, all UVs selected"

    def prepare(self, i):
        super().prepare(i)
        bpy.ops.uv.select_all(action="SELECT")

    def run(self):
        return bpy.ops.uv.align_rotation(**self._filtered(bpy.ops.uv.align_rotation, method="AUTO"))


class UvAverageIslandsScale(UvSmartProject):
    """uv_texel_equalise: Average Islands Scale on the artist UVs, timed
    alone in edit mode with every face and UV selected."""

    def __init__(self, base, case):
        super().__init__(base, case)
        apply_param_extras(base, case)
        self.impl = "bpy.ops.uv.average_islands_scale() in edit mode, all UVs selected"

    def prepare(self, i):
        super().prepare(i)
        bpy.ops.uv.select_all(action="SELECT")

    def run(self):
        return bpy.ops.uv.average_islands_scale()


class UvPackUdim(UvSmartProject):
    """uv_udim_pack: Pack Islands into the closest UDIM tile (islands
    pre-placed over op_params.tiles tiles), timed alone in edit mode with
    every face and UV selected."""

    def __init__(self, base, case):
        super().__init__(base, case)
        apply_param_extras(base, case)
        self.margin = float(case["op_params"].get("margin", 0.005))
        self.impl = ("bpy.ops.uv.pack_islands(udim_source='CLOSEST_UDIM', rotate, scale, "
                     "margin_method FRACTION, margin %g) in edit mode" % self.margin)

    def prepare(self, i):
        super().prepare(i)
        bpy.ops.uv.select_all(action="SELECT")

    def run(self):
        return bpy.ops.uv.pack_islands(**self._filtered(
            bpy.ops.uv.pack_islands, udim_source="CLOSEST_UDIM", rotate=True, scale=True,
            margin_method="FRACTION", margin=self.margin))


class BooleanModifier(ModifierApply):
    """Boolean modifier against a second object, applied (timed). Output is
    checked by closedness and volume, not counts (see README)."""
    solver = "EXACT"

    def __init__(self, base, case):
        super().__init__(base, case)
        inp = case["input"]
        pos, sizes, corners = gen_boolean_b(inp["generator"], inp["params"])
        self.cutter = new_object("cutter", build_mesh("cutter", pos, sizes, corners))
        self.cutter.hide_render = True
        self.impl = "Boolean modifier (%s solver, %s) + bpy.ops.object.modifier_apply" % (
            self.solver, case["op_params"]["operation"])

    def setup_modifier(self, obj):
        m = obj.modifiers.new("boolean", "BOOLEAN")
        m.operation = self.case["op_params"]["operation"].upper()
        solvers = m.bl_rna.properties["solver"].enum_items.keys()
        want = self.solver
        if want == "FAST" and "FAST" not in solvers:
            want = "FLOAT"  # renamed in newer Blender versions
        m.solver = want
        m.object = self.cutter
        if hasattr(m, "use_self"):
            m.use_self = False
        if hasattr(m, "use_hole_tolerant"):
            m.use_hole_tolerant = False
        self.solver_used = want
        return m

    def finish(self):
        me = self.obj.data
        c = mesh_counts(me)
        bm = bmesh.new()
        bm.from_mesh(me)
        nonmanifold = sum(1 for e in bm.edges if not e.is_manifold)
        boundary = sum(1 for e in bm.edges if e.is_boundary)
        vol = bm.calc_volume(signed=True)
        bm.free()
        remove_object(self.obj)
        return c, {"closed": nonmanifold == 0, "nonmanifold_edges": nonmanifold,
                   "boundary_edges": boundary, "volume": vol, "solver": self.solver_used}


class BooleanFast(BooleanModifier):
    solver = "FAST"


class BooleanManifold(BooleanModifier):
    solver = "MANIFOLD"


# --------------------------------------------------------------------------
# 0.3.0 ops: shape builders (revolve, loft, sweep, helix, text), array and
# STL. The shape parameters below are the reference definitions; README.md
# ("New ops") describes the same in words and meshforge-bench builds the
# same numbers (f64, stored as f32).
# --------------------------------------------------------------------------

def vase_profile(p):
    """[(r, y)]: a pole at (0, 0), n + 1 points r(t) = r0 + amp*sin(2*pi*waves*t)
    + slope*t at y = height*t (t = i/n), a pole at (0, height)."""
    n, h = int(p["n"]), float(p["height"])
    pts = [(0.0, 0.0)]
    for i in range(n + 1):
        t = i / n
        pts.append((p["r0"] + p["amp"] * math.sin(2.0 * math.pi * p["waves"] * t) + p["slope"] * t, h * t))
    pts.append((0.0, h))
    return pts


def loft_section_points(shape, n):
    """[(x, z)] of a closed section, point k at angle 2*pi*k/n from +x towards +z:
    circle = unit circle; square = the unit circle pushed out radially onto the
    square |x|, |z| <= 1 (corners included when n is a multiple of 8)."""
    out = []
    for k in range(n):
        a = 2.0 * math.pi * k / n
        c, s = math.cos(a), math.sin(a)
        if shape == "square":
            m = max(abs(c), abs(s))
            c, s = c / m, s / m
        elif shape != "circle":
            raise ValueError("unknown loft section shape %r" % shape)
        out.append((c, s))
    return out


def loft_sections(p):
    """[(points [(x, z)], y, scale)]: section k lies in the plane at height y,
    3D point (x*scale, y, z*scale)."""
    n = int(p["points"])
    return [(loft_section_points(s["shape"], n), float(s["y"]), float(s["scale"])) for s in p["sections"]]


def torus_knot_path(p):
    """Closed (p, q) torus knot, `points` samples t = 2*pi*i/points:
    ((R + r cos(q t)) cos(p t), (R + r cos(q t)) sin(p t), r sin(q t))."""
    kp, kq, R, r, n = p["p"], p["q"], p["R"], p["r"], int(p["points"])
    out = []
    for i in range(n):
        t = 2.0 * math.pi * i / n
        w = R + r * math.cos(kq * t)
        out.append((w * math.cos(kp * t), w * math.sin(kp * t), r * math.sin(kq * t)))
    return out


def helix_path(p):
    """meshforge's helix (Y up, right-handed, no taper): segments =
    turns * segments_per_turn; point i at s = i/segments, theta = 2*pi*turns*s:
    (R cos theta, pitch*turns*s, -R sin theta)."""
    turns, spt = float(p["turns"]), int(p["segments_per_turn"])
    n = int(round(turns * spt))
    if abs(n - turns * spt) > 1e-9:
        raise ValueError("turns * segments_per_turn must be a whole number")
    R, pitch = float(p["radius"]), float(p["pitch"])
    out = []
    for i in range(n + 1):
        s = i / n
        th = 2.0 * math.pi * turns * s
        out.append((R * math.cos(th), pitch * turns * s, -R * math.sin(th)))
    return out


def triangulate(sizes, corners):
    """Fan triangulation from each face's first corner (the STL input)."""
    tris = []
    k = 0
    for s in sizes:
        f = corners[k:k + s]
        for j in range(1, s - 1):
            tris.append((f[0], f[j], f[j + 1]))
        k += s
    return np.asarray(tris, dtype=np.int64)


STL_HEADER = b"meshforge-bench stl input".ljust(80, b" ")


def stl_bytes(pos, sizes, corners):
    """Binary STL of the fan-triangulated mesh: the fixed 80-byte header,
    zero facet normals, attribute 0. meshforge-bench writes the same bytes."""
    tris = triangulate(sizes, corners)
    rec = np.zeros(len(tris), dtype=[("n", "<f4", 3), ("v", "<f4", (3, 3)), ("a", "<u2")])
    rec["v"] = np.asarray(pos, dtype=np.float32)[tris]
    return STL_HEADER + struct.pack("<I", len(tris)) + rec.tobytes()


def gen_none():
    """Shape builders have no input mesh: their input is op_params."""
    return np.zeros((0, 3)), np.zeros(0, dtype=np.int64), np.zeros(0, dtype=np.int64)


def strands_ball(strands, points, clumps):
    """The strands_ball groom (README "Hair"; mirror of
    meshforge::hair_cards::synth::clumped_ball). Returns positions [n*p, 3]."""
    n, pn, c = int(strands), max(2, int(points)), max(1, int(clumps))
    R = 0.1

    def fib(m):
        i = np.arange(m, dtype=float)
        y = 1.0 - 1.2 * (i + 0.5) / m
        r = np.sqrt(np.maximum(1.0 - y * y, 0.0))
        phi = 2.399963229728653 * i
        return np.stack([r * np.cos(phi), y, r * np.sin(phi)], axis=1)

    d = fib(n)
    gd = fib(c)
    g = np.empty(n, dtype=np.int64)
    for a in range(0, n, 4096):  # nearest guide, lowest index on ties
        e = ((d[a:a + 4096, None, :] - gd[None, :, :]) ** 2).sum(axis=2)
        g[a:a + 4096] = np.argmin(e, axis=1)
    dg = gd[g]
    i = np.arange(n, dtype=float)
    L = 0.25 * (0.8 + 0.2 * np.modf(0.6180339887 * i)[0])
    side = np.stack([-d[:, 2], np.zeros(n), d[:, 0]], axis=1)
    t = np.arange(pn, dtype=float) / (pn - 1)
    T = t[None, :, None]
    shape = R * dg[:, None, :] + L[:, None, None] * (0.35 * T * dg[:, None, :])
    shape[:, :, 1] += L[:, None] * (-0.8 * t[None, :] ** 2)
    w = 0.004 * np.sin(12.0 * t[None, :] + g[:, None].astype(float))
    pos = shape + (R * d - R * dg)[:, None, :] * (1.0 - 0.75 * T) + w[:, :, None] * side[:, None, :]
    return pos.reshape(-1, 3).astype(np.float32)


def gen_stl_file(mesh):
    """The input of stl_import: `mesh` (another generator) fan-triangulated
    and welded (so the reference is the triangle mesh). The file itself is
    written by the op (untimed) with stl_bytes."""
    pos, sizes, corners = GENERATORS[mesh["generator"]](**mesh["params"])
    tris = triangulate(sizes, corners)
    return pos, np.full(len(tris), 3), tris.ravel()


def gen_cylinder_input(segments, radius, height, center=(0.0, 0.0, 0.0)):
    return gen_cylinder(segments, radius, height, center)


def mesh_closed_volume(me):
    bm = bmesh.new()
    bm.from_mesh(me)
    nonmanifold = sum(1 for e in bm.edges if not e.is_manifold)
    boundary = sum(1 for e in bm.edges if e.is_boundary)
    vol = bm.calc_volume(signed=True) if nonmanifold == 0 else None
    bm.free()
    return {"closed": nonmanifold == 0, "nonmanifold_edges": nonmanifold, "boundary_edges": boundary,
            "signed_volume": vol}


class Revolve(ModifierApply):
    """Screw modifier (angle 360, no offset, merge on the axis) on the profile as
    a polyline of edges in the XZ plane, axis Z; applied (timed)."""
    impl = "Screw modifier (360 deg, steps = segments, merge on axis) + bpy.ops.object.modifier_apply"

    def __init__(self, base, case):
        super().__init__(base, case)
        p = case["op_params"]
        if p.get("axis", "z") != "z" or float(p.get("angle_deg", 360.0)) != 360.0:
            raise ValueError("revolve: only axis z, 360 deg is supported")
        prof = vase_profile(p["profile"])
        me = bpy.data.meshes.new("profile")
        me.from_pydata([(r, 0.0, y) for r, y in prof], [(i, i + 1) for i in range(len(prof) - 1)], [])
        me.use_fake_user = True
        self.profile = me
        self.segments = int(p["segments"])
        # Untimed: Blender's face orientation depends on the profile's direction;
        # pick use_normal_flip so the solid faces outwards (what a user checks).
        # The probe uses few steps (the orientation does not depend on the step
        # count), so it leaves almost no freed pages for the measured call
        # (README "Peak memory"); MESHFORGE_BENCH_REVOLVE_PROBE_FULL=1 probes
        # at full size, to check both give the same flip.
        self.flip = False
        full = os.environ.get("MESHFORGE_BENCH_REVOLVE_PROBE_FULL") == "1"
        self.segments = int(p["segments"]) if full else min(16, int(p["segments"]))
        obj = new_object("probe", me.copy())
        m = self._screw(obj)
        bpy.ops.object.modifier_apply(modifier=m.name)
        info = mesh_closed_volume(obj.data)
        self.flip = (info["signed_volume"] or 0.0) < 0.0
        remove_object(obj)
        self.segments = int(p["segments"])
        print("REVOLVE-PROBE steps=%d flip=%s" % (int(p["segments"]) if full else min(16, int(p["segments"])), self.flip))

    def _screw(self, obj):
        m = obj.modifiers.new("screw", "SCREW")
        m.axis = "Z"
        m.angle = 2.0 * math.pi
        m.steps = self.segments
        m.render_steps = self.segments
        m.screw_offset = 0.0
        m.iterations = 1
        m.use_merge_vertices = True
        m.merge_threshold = 1e-5
        m.use_normal_calculate = False
        m.use_normal_flip = self.flip
        m.use_smooth_shade = False
        return m

    def prepare(self, i):
        self.obj = new_object("revolve", self.profile.copy())
        self.mod = self._screw(self.obj)

    def finish(self):
        c = mesh_counts(self.obj.data)
        extra = mesh_closed_volume(self.obj.data)
        extra["use_normal_flip"] = self.flip
        remove_object(self.obj)
        return c, extra


class Loft:
    """Bridge Edge Loops between consecutive sections + an n-gon on each end loop
    + Recalculate Outside, all through bmesh. The section loops (vertices and
    edges) are built untimed in prepare(); the timed part is bridge + caps +
    recalc, the work Blender's own operators do."""
    impl = ("bmesh.ops.bridge_loops per pair + bmesh.ops.contextual_create (end caps)"
            " + bmesh.ops.recalc_face_normals (section loops built untimed)")

    def __init__(self, base, case):
        self.sections = loft_sections(case["op_params"])
        self.caps = bool(case["op_params"].get("caps", True))

    def prepare(self, i):
        self.bm = bm = bmesh.new()
        self.loops = []
        for pts, y, s in self.sections:
            vs = [bm.verts.new((x * s, y, z * s)) for x, z in pts]
            self.loops.append([bm.edges.new((vs[k], vs[(k + 1) % len(vs)])) for k in range(len(vs))])

    def run(self):
        bm, loops = self.bm, self.loops
        for a, b in zip(loops, loops[1:]):
            bmesh.ops.bridge_loops(bm, edges=a + b)
        if self.caps:
            bmesh.ops.contextual_create(bm, geom=loops[0])
            bmesh.ops.contextual_create(bm, geom=loops[-1])
        bmesh.ops.recalc_face_normals(bm, faces=bm.faces)

    def dump(self, path):
        write_bm(path, self.bm)

    def finish(self):
        c = bm_counts(self.bm)
        me = bpy.data.meshes.new("loft_out")
        self.bm.to_mesh(me)
        extra = mesh_closed_volume(me)
        bpy.data.meshes.remove(me)
        self.bm.free()
        return c, extra


class CurvePipe:
    """A POLY curve through the path points with a round bevel (Bevel > Round,
    depth = radius, resolution chosen so the ring has profile_segments
    vertices), converted to a mesh. Timed: depsgraph evaluation of a fresh
    curve object + bpy.data.meshes.new_from_object (what Object > Convert > Mesh
    runs). Building the curve datablock is untimed."""
    impl = ("curve object (POLY spline, Bevel Round, fill caps) evaluated + "
            "bpy.data.meshes.new_from_object (Convert to Mesh)")

    def __init__(self, base, case):
        p = case["op_params"]
        if case["op"] == "sweep_pipe":
            self.path = torus_knot_path(p["path"])
            self.cyclic = True
            self.caps = False
        else:  # helix_tube
            self.path = helix_path(p)
            self.cyclic = False
            self.caps = bool(p.get("capped", True))
        self.radius = float(p["tube_radius"])
        n = int(p["tube_segments"])
        # Measured on Blender 5.0.1 (probe in README): a round bevel of
        # resolution k has 2k + 4 vertices around.
        if n < 4 or n % 2:
            raise ValueError("tube_segments must be even and >= 4 for a round bevel")
        self.resolution = (n - 4) // 2
        self.ring = n

    def _curve(self):
        cu = bpy.data.curves.new("pipe", "CURVE")
        cu.dimensions = "3D"
        cu.twist_mode = "MINIMUM"
        cu.fill_mode = "FULL"
        cu.bevel_mode = "ROUND"
        cu.bevel_depth = self.radius
        cu.bevel_resolution = self.resolution
        cu.use_fill_caps = self.caps
        sp = cu.splines.new("POLY")
        sp.points.add(len(self.path) - 1)
        co = np.ones((len(self.path), 4))
        co[:, :3] = self.path
        sp.points.foreach_set("co", co.ravel())
        sp.use_cyclic_u = self.cyclic
        return cu

    def prepare(self, i):
        self.obj = new_object("pipe", self._curve())
        self.out = None

    def run(self):
        dg = bpy.context.evaluated_depsgraph_get()
        dg.update()
        self.out = bpy.data.meshes.new_from_object(self.obj.evaluated_get(dg))

    def dump(self, path):
        write_meshfile(path, self.out)

    def finish(self):
        me = self.out
        c = mesh_counts(me)
        extra = mesh_closed_volume(me)
        extra["bevel_resolution"] = self.resolution
        extra["path_points"] = len(self.path)
        rings = len(self.path)
        extra["ring_vertices_measured"] = (len(me.vertices) - (2 * self.ring if self.caps else 0)) / rings
        remove_object(self.obj)
        bpy.data.meshes.remove(me)
        return c, extra


def ttf_kerning_table(path):
    """The font's own kerning, read from the file (no Blender involved):
    (pairs, cap) where pairs maps (left char code, right char code) to the
    `kern` table value in font units and cap is the OS/2 cap height. Reads
    what meshforge's layout uses: `kern` version 0, horizontal format-0
    subtables without cross-stream or variation; glyph ids from the
    (3, 1) / (0, *) cmap format-4 subtable."""
    with open(path, "rb") as f:
        b = f.read()
    n = struct.unpack_from(">H", b, 4)[0]
    tables = {}
    for i in range(n):
        tag = b[12 + 16 * i:16 + 16 * i].decode("latin-1")
        tables[tag] = struct.unpack_from(">II", b, 12 + 16 * i + 8)
    # cmap format 4: char code -> glyph id.
    co = tables["cmap"][0]
    sub = None
    for i in range(struct.unpack_from(">H", b, co + 2)[0]):
        pid, eid, off = struct.unpack_from(">HHI", b, co + 4 + 8 * i)
        if (pid, eid) == (3, 1) or (pid == 0 and sub is None):
            if struct.unpack_from(">H", b, co + off)[0] == 4:
                sub = co + off
    if sub is None:
        raise ValueError("no cmap format 4 subtable")
    seg = struct.unpack_from(">H", b, sub + 6)[0] // 2
    ends = struct.unpack_from(">%dH" % seg, b, sub + 14)
    starts = struct.unpack_from(">%dH" % seg, b, sub + 16 + 2 * seg)
    deltas = struct.unpack_from(">%dh" % seg, b, sub + 16 + 4 * seg)
    ro_at = sub + 16 + 6 * seg
    ranges = struct.unpack_from(">%dH" % seg, b, ro_at)

    def gid(code):
        for k in range(seg):
            if starts[k] <= code <= ends[k]:
                if ranges[k] == 0:
                    return (code + deltas[k]) & 0xFFFF
                g = struct.unpack_from(">H", b, ro_at + 2 * k + ranges[k] + 2 * (code - starts[k]))[0]
                return (g + deltas[k]) & 0xFFFF if g else 0
        return 0

    by_gid = {}
    if "kern" in tables:
        ko = tables["kern"][0]
        ver, nt = struct.unpack_from(">HH", b, ko)
        if ver == 0:
            at = ko + 4
            for _ in range(nt):
                _sv, length, cov = struct.unpack_from(">HHH", b, at)
                horizontal, minimum, cross = cov & 1, cov & 2, cov & 4
                if (cov >> 8) == 0 and horizontal and not cross and not minimum:
                    npairs = struct.unpack_from(">H", b, at + 6)[0]
                    for j in range(npairs):
                        l, r, v = struct.unpack_from(">HHh", b, at + 14 + 6 * j)
                        by_gid.setdefault((l, r), v)
                at += length
    oo = tables["OS/2"][0]
    cap = struct.unpack_from(">h", b, oo + 88)[0] if struct.unpack_from(">H", b, oo)[0] >= 2 else 0
    return by_gid, gid, cap


class Text:
    """A text object with the case's TrueType font, converted to a mesh. Size
    is set so a capital H is `cap_height` tall (measured untimed at size 1: the
    scale of Blender's size differs from the font's em, see README), extrude =
    depth / 2 (Blender extrudes both ways), resolution_u = curve_segments,
    left aligned with the baseline at y = 0. Timed: evaluation +
    new_from_object of a fresh text object (font loaded once, untimed)."""
    impl = ("text object (FONT curve, extrude, resolution_u, the font's kern pairs as per-character kerning) "
            "evaluated + bpy.data.meshes.new_from_object; counts after an untimed Merge by Distance")

    def __init__(self, base, case):
        p = case["op_params"]
        self.font = bpy.data.fonts.load(os.path.join(REPO_ROOT, p["font"]))
        self.body = p["text"]
        self.depth = float(p["depth"])
        self.res = int(p["curve_segments"])
        setup = case.get("_mem_setup")
        if setup:
            # Memory-pass child: the timing process's probe results, so no
            # untimed probe evaluations leave freed pages for the measured
            # call (README "Peak memory").
            self.h_at_size1 = setup["h_at_size1"]
            self.depth_at_size1 = setup["depth_at_size1"]
            self.size = setup["size"]
            self.kerns = [tuple(k) for k in setup["kerns"]]
            return
        cu = self._curve("H", 1.0)
        obj = new_object("probe", cu)
        dg = bpy.context.evaluated_depsgraph_get()
        dg.update()
        me = bpy.data.meshes.new_from_object(obj.evaluated_get(dg))
        zs = np.empty(len(me.vertices) * 3)
        me.vertices.foreach_get("co", zs)
        zs = zs.reshape(-1, 3)
        self.h_at_size1 = float(zs[:, 1].max() - zs[:, 1].min())
        self.depth_at_size1 = float(zs[:, 2].max() - zs[:, 2].min())
        remove_object(obj)
        bpy.data.meshes.remove(me)
        self.size = float(p["cap_height"]) / self.h_at_size1
        # Font kerning (untimed setup). Blender 5.0.1 does not apply the
        # font's `kern` table (measured: README, text_ttf), so the pairs are
        # set as per-character kerning, as a user would in edit mode, to lay
        # out the same glyph positions as meshforge, which applies them.
        # body_format[i].kerning moves the characters after i. Its world
        # step per unit differs between pairs (measured on 5.0.1: 0.0354 for
        # "HH", 0.0310 for "RG" at this size; linear in the value), so it is
        # measured on each kerned pair itself: the right glyph's shift for
        # kerning 1 on the left one.
        pairs, gid, cap_units = ttf_kerning_table(os.path.join(REPO_ROOT, p["font"]))
        if cap_units <= 0:
            raise ValueError("font has no OS/2 cap height")
        world_per_unit_font = float(p["cap_height"]) / cap_units
        self.kerns = []
        for i in range(1, len(self.body)):
            a, c = self.body[i - 1], self.body[i]
            if c.isspace():
                continue
            v = pairs.get((gid(ord(a)), gid(ord(c))), 0)
            if v:
                step = self._max_x(a + c, 1.0) - self._max_x(a + c, None)
                # The probe assumes the right glyph ends the pair; a left
                # glyph that overhangs it would give 0 or a wrong step.
                if not (1e-5 < step < 1.0):
                    raise ValueError(f"kerning step {step} for {a + c!r} out of range")
                self.kerns.append((i - 1, a + c, v, step, v * world_per_unit_font / step))

    def mem_setup(self):
        return {"h_at_size1": self.h_at_size1, "depth_at_size1": self.depth_at_size1,
                "size": self.size, "kerns": [list(k) for k in self.kerns]}

    def _curve(self, body, size):
        cu = bpy.data.curves.new("text", "FONT")
        cu.font = self.font
        cu.body = body
        cu.size = size
        cu.extrude = self.depth / 2.0
        cu.resolution_u = self.res
        cu.align_x = "LEFT"
        cu.bevel_depth = 0.0
        cu.offset = 0.0
        return cu

    def _max_x(self, body, kern0):
        cu = self._curve(body, self.size)
        if kern0 is not None:
            cu.body_format[0].kerning = kern0
        obj = new_object("probe", cu)
        dg = bpy.context.evaluated_depsgraph_get()
        dg.update()
        me = bpy.data.meshes.new_from_object(obj.evaluated_get(dg))
        xs = np.empty(len(me.vertices) * 3)
        me.vertices.foreach_get("co", xs)
        remove_object(obj)
        bpy.data.meshes.remove(me)
        return float(xs.reshape(-1, 3)[:, 0].max())

    def prepare(self, i):
        cu = self._curve(self.body, self.size)
        for at, _pair, _v, _step, k in self.kerns:
            cu.body_format[at].kerning = k
        self.obj = new_object("text", cu)
        self.out = None
        self.welded = None

    def run(self):
        dg = bpy.context.evaluated_depsgraph_get()
        dg.update()
        self.out = bpy.data.meshes.new_from_object(self.obj.evaluated_get(dg))

    def _weld(self):
        """Untimed: Blender's result after Merge by Distance (1e-6). Its caps
        are separate from the walls; welded, it has the structure of
        meshforge's closed solid, and its counts are the case's counts
        (README, text_ttf). Positions do not move."""
        if self.welded is None:
            bm = bmesh.new()
            bm.from_mesh(self.out)
            bmesh.ops.remove_doubles(bm, verts=bm.verts, dist=1e-6)
            me = bpy.data.meshes.new("text_welded")
            bm.to_mesh(me)
            bm.free()
            self.welded = me
        return self.welded

    def dump(self, path):
        write_meshfile(path, self._weld())

    def finish(self):
        raw = self.out
        me = self._weld()
        c = mesh_counts(me)
        extra = mesh_closed_volume(me)
        raw_q = mesh_closed_volume(raw)
        extra.update({"size": self.size, "h_height_at_size_1": self.h_at_size1,
                      "depth_at_size_1": self.depth_at_size1,
                      "counts_are": "after an untimed Merge by Distance (1e-6); raw_counts = as new_from_object returned them",
                      "raw_counts": mesh_counts(raw),
                      "raw_boundary_edges": raw_q["boundary_edges"],
                      "raw_nonmanifold_edges": raw_q["nonmanifold_edges"],
                      "kern_pairs": [{"pair": pair, "font_units": v, "world_per_kerning_unit": step,
                                      "kerning": k} for _at, pair, v, step, k in self.kerns]})
        remove_object(self.obj)
        bpy.data.meshes.remove(raw)
        bpy.data.meshes.remove(me)
        return c, extra


class ArrayMod(ModifierApply):
    """Array modifier, applied (timed). linear: constant offset (relative
    offset off); radial: object offset by an empty at the origin rotated by
    angle/count about the axis (copy k = that rotation k times)."""
    impl = "Array modifier + bpy.ops.object.modifier_apply"

    def __init__(self, base, case):
        super().__init__(base, case)
        p = case["op_params"]
        self.empty = None
        if p["mode"] == "radial":
            if list(p.get("axis", [0, 0, 1])) != [0, 0, 1] or any(p.get("centre", [0, 0, 0])):
                raise ValueError("radial array: only axis +z through the origin")
            self.empty = bpy.data.objects.new("array_offset", None)
            bpy.context.scene.collection.objects.link(self.empty)
            self.empty.rotation_euler = (0.0, 0.0, math.radians(float(p["angle_deg"]) / int(p["count"])))
            bpy.context.view_layer.update()
        self.impl = "Array modifier (%s) + bpy.ops.object.modifier_apply" % p["mode"]

    def close(self):
        if self.empty is not None:
            bpy.data.objects.remove(self.empty, do_unlink=True)
            self.empty = None

    def setup_modifier(self, obj):
        p = self.case["op_params"]
        m = obj.modifiers.new("array", "ARRAY")
        m.fit_type = "FIXED_COUNT"
        m.count = int(p["count"])
        m.use_relative_offset = False
        m.use_constant_offset = p["mode"] == "linear"
        if p["mode"] == "linear":
            m.constant_offset_displace = p["offset"]
        m.use_object_offset = self.empty is not None
        if self.empty is not None:
            m.offset_object = self.empty
        md = float(p.get("merge_distance", 0.0))
        m.use_merge_vertices = md > 0.0
        m.merge_threshold = md
        m.use_merge_vertices_cap = False
        return m

    def finish(self):
        c = mesh_counts(self.obj.data)
        extra = mesh_closed_volume(self.obj.data)
        remove_object(self.obj)
        return c, extra


class StlExport:
    """bpy.ops.wm.stl_export (binary, whole scene, no modifiers, default axes:
    no conversion). The written file goes to the mesh dir for bench-quality."""
    impl = "bpy.ops.wm.stl_export (binary)"

    def __init__(self, base, case):
        self.base = base
        self.obj = new_object("stl_src", base)
        self.tmpdir = tempfile.mkdtemp(prefix="meshforge-bench-")
        self.path = os.path.join(self.tmpdir, "out.stl")
        props = bpy.ops.wm.stl_export.get_rna_type().properties.keys()
        wanted = {"filepath": self.path, "ascii_format": False, "export_selected_objects": False,
                  "apply_modifiers": False, "global_scale": 1.0, "use_scene_unit": False,
                  "forward_axis": "Y", "up_axis": "Z", "use_batch": False}
        self.kwargs = {k: v for k, v in wanted.items() if k in props}

    def prepare(self, i):
        if os.path.exists(self.path):
            os.remove(self.path)

    def run(self):
        bpy.ops.wm.stl_export(**self.kwargs)

    def dump(self, path):
        import shutil
        write_meshfile(path, self.base)
        shutil.copyfile(self.path, path[:-len(".mfbq")] + ".stl")

    def finish(self):
        extra = {"stl_bytes": os.path.getsize(self.path)}
        os.remove(self.path)
        return mesh_counts(self.base), extra

    def close(self):
        bpy.data.objects.remove(self.obj, do_unlink=True)
        try:
            os.rmdir(self.tmpdir)
        except OSError:
            pass


class StlImport:
    """bpy.ops.wm.stl_import of the case's STL file (written untimed with
    stl_bytes; its sha256 is recorded so both sides provably read the same
    bytes). Default options: no facet normals, no axis change, scale 1."""
    impl = "bpy.ops.wm.stl_import"

    def __init__(self, base, case):
        inp = case["input"]["params"]["mesh"]
        pos, sizes, corners = GENERATORS[inp["generator"]](**inp["params"])
        data = stl_bytes(pos, sizes, corners)
        self.sha = hashlib.sha256(data).hexdigest()
        self.tmpdir = tempfile.mkdtemp(prefix="meshforge-bench-")
        self.path = os.path.join(self.tmpdir, "in.stl")
        with open(self.path, "wb") as f:
            f.write(data)
        props = bpy.ops.wm.stl_import.get_rna_type().properties.keys()
        wanted = {"filepath": self.path, "global_scale": 1.0, "use_scene_unit": False,
                  "use_facet_normal": False, "forward_axis": "Y", "up_axis": "Z", "use_mesh_validate": False}
        self.kwargs = {k: v for k, v in wanted.items() if k in props}

    def prepare(self, i):
        self.before = set(bpy.data.objects)

    def run(self):
        bpy.ops.wm.stl_import(**self.kwargs)

    def _new(self):
        new = [o for o in bpy.data.objects if o not in self.before]
        if len(new) != 1:
            raise RuntimeError("stl_import made %d objects" % len(new))
        return new[0]

    def dump(self, path):
        write_meshfile(path, self._new().data)

    def finish(self):
        obj = self._new()
        c = mesh_counts(obj.data)
        extra = mesh_closed_volume(obj.data)
        extra["input_sha256"] = self.sha
        remove_object(obj)
        return c, extra

    def close(self):
        os.remove(self.path)
        os.rmdir(self.tmpdir)



def gen_pbr_glb(segments, rings, texture_size=None, seed=None):
    """gltf_roundtrip: the file comes from `meshforge-bench --write-inputs`
    (MESHFORGE_BENCH_INPUTS); its mesh is this UV sphere (input counts only)."""
    return gen_uv_sphere(segments, rings, 1.0)


class GltfRoundtrip:
    """bpy.ops.import_scene.gltf then bpy.ops.export_scene.gltf (GLB) of the
    case's textured file (both timed, like meshforge's import + export).
    The file is written once per run by `meshforge-bench --write-inputs` into
    $MESHFORGE_BENCH_INPUTS; both sides record its sha256. Everything the
    import made (objects, meshes, materials, images) is removed after each
    repeat, untimed."""
    impl = "bpy.ops.import_scene.gltf + bpy.ops.export_scene.gltf (GLB)"

    def __init__(self, base, case):
        self.path = bench_input_file(case["name"] + ".glb")
        self.sha = sha256_file(self.path)
        self.tmpdir = tempfile.mkdtemp(prefix="meshforge-bench-")
        self.out = os.path.join(self.tmpdir, "out.glb")
        iprops = bpy.ops.import_scene.gltf.get_rna_type().properties.keys()
        self.ikw = {k: v for k, v in {"filepath": self.path}.items() if k in iprops}
        eprops = bpy.ops.export_scene.gltf.get_rna_type().properties.keys()
        wanted = {"filepath": self.out, "export_format": "GLB", "use_selection": False,
                  "export_apply": False, "export_image_format": "AUTO",
                  "export_vertex_color": "ACTIVE", "export_yup": True}
        self.ekw = {k: v for k, v in wanted.items() if k in eprops}

    def _snapshot(self):
        return {k: set(getattr(bpy.data, k)) for k in ("objects", "meshes", "materials", "images", "textures", "node_groups", "collections")}

    def prepare(self, i):
        self.before = self._snapshot()
        if os.path.exists(self.out):
            os.remove(self.out)

    def run(self):
        bpy.ops.import_scene.gltf(**self.ikw)
        bpy.ops.export_scene.gltf(**self.ekw)

    def _new_meshes(self):
        return [o for o in bpy.data.objects if o not in self.before["objects"] and o.type == "MESH"]

    def dump(self, path):
        import shutil
        objs = self._new_meshes()
        if len(objs) != 1:
            raise RuntimeError("gltf import made %d mesh objects" % len(objs))
        write_meshfile(path, objs[0].data)
        shutil.copyfile(self.out, path[:-len(".mfbq")] + ".glb")

    def finish(self):
        objs = self._new_meshes()
        if len(objs) != 1:
            raise RuntimeError("gltf import made %d mesh objects" % len(objs))
        c = mesh_counts(objs[0].data)
        extra = {"input_sha256": self.sha, "glb_bytes": os.path.getsize(self.out),
                 "images": sum(1 for x in bpy.data.images if x not in self.before["images"]),
                 "materials": sum(1 for x in bpy.data.materials if x not in self.before["materials"])}
        for o in [o for o in bpy.data.objects if o not in self.before["objects"]]:
            bpy.data.objects.remove(o, do_unlink=True)
        for k in ("meshes", "materials", "images", "textures", "node_groups", "collections"):
            coll = getattr(bpy.data, k)
            for x in [x for x in coll if x not in self.before[k]]:
                coll.remove(x)
        return c, extra

    def close(self):
        if os.path.exists(self.out):
            os.remove(self.out)
        os.rmdir(self.tmpdir)


def glb_summary(path):
    """Read the GLB JSON chunk and report vertex/index counts actually written."""
    with open(path, "rb") as f:
        magic, _version, _length = struct.unpack("<4sII", f.read(12))
        if magic != b"glTF":
            return {"glb_error": "bad magic"}
        clen, ctype = struct.unpack("<II", f.read(8))
        doc = json.loads(f.read(clen))
    acc = doc.get("accessors", [])
    verts = 0
    indices = 0
    for m in doc.get("meshes", []):
        for prim in m.get("primitives", []):
            verts += acc[prim["attributes"]["POSITION"]]["count"]
            if "indices" in prim:
                indices += acc[prim["indices"]]["count"]
    return {"glb_vertices": verts, "glb_triangles": indices // 3}



# --------------------------------------------------------------------------
# Animation rows (README "Animation"): a skinned, morphing, animated tube
# creature (written by meshforge-bench --write-inputs), imported and
# exported; and the shape-key blend at scale.
# --------------------------------------------------------------------------

def gen_anim_glb(around, rings, length=4.0, radius=0.25, **_):
    """anim_import / anim_export: the file comes from `meshforge-bench
    --write-inputs`; its mesh is this tube (input counts only): `around`
    vertices per ring, rings + 1 rings along +Y, open ends."""
    a, r = int(around), int(rings)
    y = length * np.arange(r + 1) / r
    t = 2.0 * np.pi * np.arange(a) / a
    Y, T = np.meshgrid(y, t, indexing="ij")
    pos = np.stack([radius * np.cos(T), Y, radius * np.sin(T)], axis=-1).reshape(-1, 3)
    rr = np.repeat(np.arange(r), a)
    aa = np.tile(np.arange(a), r)

    def v(ri, ai):
        return ri * a + ai % a

    quads = np.stack([v(rr, aa), v(rr + 1, aa), v(rr + 1, aa + 1), v(rr, aa + 1)], axis=1)
    return pos, np.full(len(quads), 4), quads.ravel()


def anim_input(case):
    return bench_input_file(case["name"] + ".glb")


ANIM_DATA = ("objects", "meshes", "armatures", "actions", "materials", "images",
             "textures", "node_groups", "collections", "shape_keys")


def anim_snapshot():
    return {k: set(getattr(bpy.data, k)) for k in ANIM_DATA if hasattr(bpy.data, k)}


def anim_cleanup(before):
    for o in [o for o in bpy.data.objects if o not in before["objects"]]:
        bpy.data.objects.remove(o, do_unlink=True)
    for k in ANIM_DATA:
        if k in ("objects", "shape_keys") or k not in before:
            continue
        coll = getattr(bpy.data, k)
        for x in [x for x in coll if x not in before[k]]:
            coll.remove(x)


def anim_import_kw(path):
    props = bpy.ops.import_scene.gltf.get_rna_type().properties.keys()
    return {k: v for k, v in {"filepath": path}.items() if k in props}


def anim_mesh_objects(before):
    """The mesh objects the import made, leaving out the importer's helper
    meshes (bone display shapes in its glTF_not_exported collection): the
    creature. Several left: the one with the most vertices first."""
    objs = [o for o in bpy.data.objects if o not in before["objects"] and o.type == "MESH"
            and not any(c.name.startswith("glTF_not_exported") for c in o.users_collection)]
    objs.sort(key=lambda o: -len(o.data.vertices))
    return objs[:1] if objs and len(objs[0].data.vertices) > 100 else objs


def write_posed_y_up(path, obj):
    """The evaluated (posed, morphed) mesh of `obj` in world space, converted
    back to glTF's Y-up axes ((x, y, z) -> (x, z, -y)), as .mfbq."""
    from mathutils import Matrix
    dg = bpy.context.evaluated_depsgraph_get()
    ev = obj.evaluated_get(dg)
    me = bpy.data.meshes.new_from_object(ev, preserve_all_data_layers=False, depsgraph=dg)
    y_up = Matrix(((1, 0, 0, 0), (0, 0, 1, 0), (0, -1, 0, 0), (0, 0, 0, 1)))
    me.transform(y_up @ obj.matrix_world)
    write_meshfile(path, me)
    bpy.data.meshes.remove(me)


class AnimImport:
    """bpy.ops.import_scene.gltf of the animated creature (mesh, armature and
    skin, shape keys, the action), timed. Dumped: the mesh posed at
    op_params.pose_time (scene frame = the action's first frame + time x
    fps), evaluated, in Y-up. Everything the import made is removed after
    each repeat, untimed."""
    impl = "bpy.ops.import_scene.gltf (skin, shape keys, animation)"

    def __init__(self, base, case):
        self.path = anim_input(case)
        self.sha = sha256_file(self.path)
        self.kw = anim_import_kw(self.path)
        self.pose_time = float(case.get("op_params", {}).get("pose_time", 1.0))

    def prepare(self, i):
        self.before = anim_snapshot()

    def run(self):
        bpy.ops.import_scene.gltf(**self.kw)

    def dump(self, path):
        objs = anim_mesh_objects(self.before)
        if len(objs) != 1:
            raise RuntimeError("gltf import made %d mesh objects" % len(objs))
        sc = bpy.context.scene
        acts = [a for a in bpy.data.actions if a not in self.before["actions"]]
        start = min((a.frame_range[0] for a in acts), default=0.0)
        f = start + self.pose_time * sc.render.fps / sc.render.fps_base
        sc.frame_set(int(math.floor(f)), subframe=f - math.floor(f))
        write_posed_y_up(path, objs[0])
        sc.frame_set(1)

    def finish(self):
        objs = anim_mesh_objects(self.before)
        if len(objs) != 1:
            raise RuntimeError("gltf import made %d mesh objects" % len(objs))
        me = objs[0].data
        c = mesh_counts(me)
        keys = len(me.shape_keys.key_blocks) - 1 if me.shape_keys else 0
        acts = [a for a in bpy.data.actions if a not in self.before["actions"]]
        extra = {"input_sha256": self.sha, "shape_keys": keys, "actions": len(acts),
                 "fcurves": sum(len(getattr(a, "fcurves", [])) for a in acts)}
        anim_cleanup(self.before)
        return c, extra


class AnimExport:
    """The creature imported once (untimed); timed: bpy.ops.export_scene.gltf
    (GLB) with the skin, shape keys (normals too) and the animation, keyframes
    as they are (export_force_sampling off where the exporter has it).
    Dumped: the GLB (bench-quality reads it back with meshforge's importer)."""
    impl = "bpy.ops.export_scene.gltf (GLB; skins, morph targets with normals, animations, no forced sampling)"

    def __init__(self, base, case):
        self.path = anim_input(case)
        self.sha = sha256_file(self.path)
        self.before = anim_snapshot()
        bpy.ops.import_scene.gltf(**anim_import_kw(self.path))
        objs = anim_mesh_objects(self.before)
        if len(objs) != 1:
            raise RuntimeError("gltf import made %d mesh objects" % len(objs))
        self.obj = objs[0]
        self.tmpdir = tempfile.mkdtemp(prefix="meshforge-bench-")
        self.out = os.path.join(self.tmpdir, "out.glb")
        props = bpy.ops.export_scene.gltf.get_rna_type().properties.keys()
        wanted = {"filepath": self.out, "export_format": "GLB", "use_selection": False,
                  "export_apply": False, "export_yup": True, "export_animations": True,
                  "export_skins": True, "export_morph": True, "export_morph_normal": True,
                  "export_force_sampling": False}
        self.kw = {k: v for k, v in wanted.items() if k in props}
        self.kw_used = sorted(k for k in self.kw if k != "filepath")

    def prepare(self, i):
        if os.path.exists(self.out):
            os.remove(self.out)

    def run(self):
        bpy.ops.export_scene.gltf(**self.kw)

    def dump(self, path):
        import shutil
        write_meshfile(path, self.obj.data)
        shutil.copyfile(self.out, path[:-len(".mfbq")] + ".glb")

    def finish(self):
        return mesh_counts(self.obj.data), {"input_sha256": self.sha, "glb_bytes": os.path.getsize(self.out),
                                            "export_options": self.kw_used}

    def close(self):
        anim_cleanup(self.before)
        if os.path.exists(self.out):
            os.remove(self.out)
        os.rmdir(self.tmpdir)


def key_offsets(k, co):
    """Shape key k's offsets at positions co (n x 3), as meshforge-bench's
    anim::key_offset (f64, stored f32)."""
    a = 0.01 * ((k % 5) + 1)
    b = 0.005 * (k % 7)
    c = [(k & 1), (k >> 1) & 1, (k >> 2) & 1]
    x, y, z = co[:, 0], co[:, 1], co[:, 2]
    return np.stack([a * c[0] * x + b * y * z, a * c[1] * y + b * x * z, a * c[2] * z + b * x * y], axis=1)


def key_value(k):
    return ((k * 7) % 11) / 10.0


class ShapeKeyBlend:
    """op_params.keys shape keys on the input mesh (absolute key positions =
    basis + key_offsets, untimed). Timed: set every key's value, evaluate
    the depsgraph and read the evaluated vertex positions (foreach_get)."""
    impl = "ShapeKey.value for every key + evaluated_depsgraph_get + evaluated mesh vertices.foreach_get(co)"

    def __init__(self, base, case):
        self.n = int(case["op_params"]["keys"])
        self.obj = new_object("blend", base.copy())
        me = self.obj.data
        nv = len(me.vertices)
        co = np.empty(nv * 3, dtype=np.float32)
        me.vertices.foreach_get("co", co)
        co = co.reshape(-1, 3).astype(np.float64)
        self.obj.shape_key_add(name="Basis", from_mix=False)
        for k in range(self.n):
            kb = self.obj.shape_key_add(name="k%02d" % k, from_mix=False)
            kb.data.foreach_set("co", (co + key_offsets(k, co)).astype(np.float32).ravel())
        self.out = np.empty(nv * 3, dtype=np.float32)

    def prepare(self, i):
        for kb in self.obj.data.shape_keys.key_blocks[1:]:
            kb.value = 0.0
        bpy.context.evaluated_depsgraph_get().update()

    def run(self):
        kbs = self.obj.data.shape_keys.key_blocks
        for k in range(self.n):
            kbs[k + 1].value = key_value(k)
        dg = bpy.context.evaluated_depsgraph_get()
        ev = self.obj.evaluated_get(dg)
        ev.data.vertices.foreach_get("co", self.out)

    def dump(self, path):
        me = bpy.data.meshes.new_from_object(self.obj.evaluated_get(bpy.context.evaluated_depsgraph_get()))
        me.vertices.foreach_set("co", self.out)
        write_meshfile(path, me)
        bpy.data.meshes.remove(me)

    def finish(self):
        return mesh_counts(self.obj.data), {"keys": self.n}

    def close(self):
        remove_object(self.obj)


# --------------------------------------------------------------------------
# Cloth (README "Cloth"): the case input is the cloth, op_params.colliders
# the static colliders (inputs in the same form), op_params.pins the pinned
# vertex ids. Matched with meshforge: sizes, mass per area (Blender's vertex
# mass = density * area / vertex count), gravity (scene gravity), frame rate
# and simulated frames (speed multiplier 1), collision distance (the cloth's
# distance_min; colliders' outer thickness at its minimum), pins (a vertex
# group with weight 1). Not matched: solver knobs (Blender's default
# stiffness, its quality steps and collision quality from op_params.blender).
# Timed: frames 2..frames+1 after frame 1 (the rest state) was evaluated
# untimed in prepare, each frame's evaluated positions read in the timed
# loop (meshforge's side reads its positions every frame too).
# --------------------------------------------------------------------------

# Frames at the end of a cloth run whose crossing pairs bench-quality
# averages (meshforge-bench's cloth::TAIL_FRAMES).
CLOTH_TAIL_FRAMES = 24


def write_tail(path, frames):
    """`<case>.tail.f32` (meshforge-bench's tailfile): MFXT, frame and
    vertex counts (u32 LE), then each frame's positions as f32 LE."""
    nv = len(frames[0]) if frames else 0
    with open(path, "wb") as f:
        f.write(b"MFXT" + struct.pack("<2I", len(frames), nv))
        for fr in frames:
            f.write(np.ascontiguousarray(fr, dtype="<f4").tobytes())


def _self_radius(me, thickness):
    """meshforge's self-collision contact radius for mesh `me` (ops/cloth/
    selfcol.rs, contact_edge): min(thickness, 0.4 x e), e = the mean edge,
    at most 1.5 median edges and 1.5 x sqrt(2 x median triangle area)
    (faces fanned from their first corner; medians take the upper middle)."""
    co = np.empty(len(me.vertices) * 3, dtype=np.float64)
    me.vertices.foreach_get("co", co)
    co = co.reshape(-1, 3)
    ev = np.empty(len(me.edges) * 2, dtype=np.int64)
    me.edges.foreach_get("vertices", ev)
    ev = ev.reshape(-1, 2)
    lens = np.linalg.norm(co[ev[:, 1]] - co[ev[:, 0]], axis=1)
    lens = lens[lens > 0]
    if len(lens) == 0:
        return 0.0
    def upper_median(a):
        return float(np.partition(a, len(a) // 2)[len(a) // 2]) if len(a) else 0.0
    areas = []
    for poly in me.polygons:
        vs = list(poly.vertices)
        for k in range(1, len(vs) - 1):
            a, b, c = co[vs[0]], co[vs[k]], co[vs[k + 1]]
            areas.append(0.5 * np.linalg.norm(np.cross(b - a, c - a)))
    e = min(float(lens.mean()), 1.5 * upper_median(lens), 1.5 * math.sqrt(2.0 * max(upper_median(np.array(areas)), 0.0)))
    return min(thickness, 0.4 * e)


def _mesh_area(me):
    a = np.empty(len(me.polygons), dtype=np.float64)
    me.polygons.foreach_get("area", a)
    return float(a.sum())


def _rms_speed(a, b, free, fps):
    d = (b - a)[free]
    return float(np.sqrt((d * d).sum(axis=1).mean()) * fps) if len(d) else 0.0


def _rest_frame(speeds, eps, run=3):
    n = 0
    for i, sp in enumerate(speeds):
        if sp < eps:
            n += 1
            if n == run:
                return i + 2 - run
        else:
            n = 0
    return None


class Cloth:
    def __init__(self, base, case):
        p = case["op_params"]
        self.base = base
        self.p = p
        # Set by run_case on the repeat it dumps only (never in mem_pass):
        # the kept frames would count in the measured memory.
        self.keep_tail = False
        self.tail = []
        self.frames = int(p.get("frames", 48))
        self.fps = float(p.get("fps", 24.0))
        pins = p.get("pins", [])
        if isinstance(pins, dict):
            # {"radius_xy": r}: every vertex with x^2 + y^2 <= r^2 (the
            # Cusick test's clamped centre).
            co = np.empty(len(base.vertices) * 3, dtype=np.float32)
            base.vertices.foreach_get("co", co)
            co = co.reshape(-1, 3).astype(np.float64)
            r2 = float(pins["radius_xy"]) ** 2 * (1.0 + 1e-6)
            self.pins = [int(i) for i in np.nonzero(co[:, 0] ** 2 + co[:, 1] ** 2 <= r2)[0]]
        else:
            self.pins = [int(v) for v in pins]
        self.density = float(p.get("density", 0.15))
        self.thickness = float(p.get("thickness", 0.005))
        self.gravity = tuple(p.get("gravity", [0.0, 0.0, -9.81]))
        self.rest_eps = float(p.get("rest_speed", 0.01))
        self.converged = bool(case.get("quality", {}).get("converged"))
        b = p.get("blender", {})
        # Blender's stiffness stays at its defaults (our side is calibrated
        # against them; README "Cloth bending" and "Cloth membrane").
        for k in ("tension_stiffness", "compression_stiffness", "shear_stiffness", "bending_stiffness"):
            if k in b:
                raise ValueError("blender.%s: not supported (rows are calibrated at Blender's defaults)" % k)
        self.quality = int(b.get("quality", 5))
        self.collision_quality = int(b.get("collision_quality", 2))
        # Self-collision on, like ours in the bench rows (the library has it
        # off by default), at our settings:
        # its distance is our contact radius (min(thickness, 0.4 x contact
        # edge), the formula of meshforge's ops/cloth/selfcol.rs, computed
        # here from the same mesh), and its friction is 5, the collider
        # friction our rows' Coulomb friction is calibrated from (README
        # "Cloth friction"; self-contacts themselves were not measured).
        # Its impulse clamp stays at its default (off).
        self.self_collision = bool(b.get("self_collision", True))
        self.self_distance = float(b.get("self_distance_min", _self_radius(base, self.thickness)))
        self.self_friction = float(b.get("self_friction", 5.0))
        self.self_settings = {}
        self.colliders = []
        for c in p.get("colliders", []):
            pos, sizes, corners = GENERATORS[c["generator"]](**c.get("params", {}))
            self.colliders.append(build_mesh(case["name"] + "_collider", pos, sizes, corners))
        n = len(base.vertices)
        self.free = np.ones(n, dtype=bool)
        self.free[self.pins] = False
        # Blender's stiffness and damping act per vertex, not per area, so
        # the true mass per area (density * area / n, tiny on a fine mesh)
        # leaves its default cloth so over-damped that it barely moves
        # (measured: rms 0.002 m/s instead of falling). Its dynamics depend
        # only on force/mass, so the case uses its own default cloth vertex
        # mass (blender.vertex_mass, 0.3 kg); gravity-driven motion does not
        # depend on mass otherwise. The physical density is still recorded.
        self.true_vmass = self.density * _mesh_area(base) / n
        self.vmass = float(b.get("vertex_mass", self.true_vmass))
        self.impl = ("Cloth modifier (quality %d, collision quality %d, self-collision %s, vertex mass %.3g kg) "
                     "+ Collision modifier on %d collider(s), scene.frame_set per frame" % (
                         self.quality, self.collision_quality, "on" if self.self_collision else "off",
                         self.vmass, len(self.colliders)))

    def prepare(self, i):
        self._setup(self.quality)

    def _setup(self, quality):
        scene = bpy.context.scene
        scene.render.fps = int(round(self.fps))
        scene.render.fps_base = 1.0
        scene.use_gravity = True
        scene.gravity = self.gravity
        scene.frame_start = 1
        scene.frame_end = self.frames + 1
        self.col_objs = []
        for k, me in enumerate(self.colliders):
            o = new_object("collider%d" % k, me.copy())
            o.modifiers.new("Collision", "COLLISION")
            o.collision.thickness_outer = 0.001
            self.col_objs.append(o)
        self.obj = new_object("cloth", self.base.copy())
        if self.pins:
            vg = self.obj.vertex_groups.new(name="pin")
            vg.add(self.pins, 1.0, "REPLACE")
        mod = self.obj.modifiers.new("Cloth", "CLOTH")
        st = mod.settings
        st.quality = quality
        st.mass = self.vmass
        st.time_scale = 1.0
        if self.pins:
            st.vertex_group_mass = "pin"
        cs = mod.collision_settings
        cs.use_collision = bool(self.colliders)
        cs.collision_quality = self.collision_quality
        cs.distance_min = self.thickness
        cs.use_self_collision = self.self_collision
        cs.self_distance_min = self.self_distance
        cs.self_friction = self.self_friction
        # Blender's self-collision settings as it reports them (not set here).
        self.self_settings = {
            k: getattr(cs, k) for k in sorted(pr.identifier for pr in cs.bl_rna.properties)
            if k.startswith("self_") and isinstance(getattr(cs, k), (bool, int, float, str))
        }
        mod.point_cache.frame_start = 1
        mod.point_cache.frame_end = self.frames + 1
        self.mod = mod
        scene.frame_set(1)
        self.last = self._positions()

    def _eval_write(self, path=None):
        # The modifier stack's result (to_mesh), not the object's own data.
        dg = bpy.context.evaluated_depsgraph_get()
        ob = self.obj.evaluated_get(dg)
        me = ob.to_mesh()
        try:
            if path:
                write_meshfile(path, me)
            co = np.empty(len(me.vertices) * 3, dtype=np.float32)
            me.vertices.foreach_get("co", co)
            return co.reshape(-1, 3).astype(np.float64), mesh_counts(me)
        finally:
            ob.to_mesh_clear()

    def _positions(self):
        return self._eval_write()[0]

    def run(self):
        scene = bpy.context.scene
        self.frame_ms, self.speeds = [], []
        # The last CLOTH_TAIL_FRAMES frames' positions (read untimed, like
        # the speeds), for bench-quality's mean crossing count.
        self.tail = []
        last = self.last
        for f in range(2, self.frames + 2):
            t = time.perf_counter()
            scene.frame_set(f)
            self.frame_ms.append((time.perf_counter() - t) * 1000.0)
            cur = self._positions()
            self.speeds.append(_rms_speed(last, cur, self.free, self.fps))
            if self.keep_tail and f >= self.frames + 2 - CLOTH_TAIL_FRAMES:
                self.tail.append(cur.astype(np.float32))
            last = cur
        self.final = last

    def dump(self, path):
        self._eval_write(path)
        if self.tail:
            write_tail(path[:-len(".mfbq")] + ".tail.f32", self.tail)
        if self.converged:
            # Untimed: the same case at 4x the quality steps; bench-quality
            # measures the timed result against it.
            keep = (self.obj, self.col_objs, self.last)
            self._setup(self.quality * 4)
            for f in range(2, self.frames + 2):
                bpy.context.scene.frame_set(f)
            self._eval_write(path[:-len(".mfbq")] + ".reference.mfbq")
            remove_object(self.obj)
            for o in self.col_objs:
                remove_object(o)
            self.obj, self.col_objs, self.last = keep
            bpy.context.scene.frame_set(self.frames + 1)

    def finish(self):
        c = self._eval_write()[1]
        start = self.last
        pins_moved = int(np.count_nonzero(np.any(self.final[~self.free] != start[~self.free], axis=1)))
        rest = _rest_frame(self.speeds, self.rest_eps)
        secs = self.frames / self.fps
        total = sum(self.frame_ms)
        extra = {
            "frames": self.frames,
            "sim_seconds": secs,
            "ms_per_sim_s": total / secs,
            "frame_ms": self.frame_ms,
            "rms_speed": self.speeds,
            "rest_frame": rest,
            "ms_to_rest": sum(self.frame_ms[:rest]) if rest else None,
            "quality_steps": self.quality,
            "collision_quality": self.collision_quality,
            "self_collision": self.self_collision,
            "self_collision_settings": self.self_settings,
            "vertex_mass": self.vmass,
            "true_vertex_mass": self.true_vmass,
            "pins_moved": pins_moved,
        }
        remove_object(self.obj)
        for o in self.col_objs:
            remove_object(o)
        return c, extra

    def close(self):
        for me in self.colliders:
            if me.users == 0:
                bpy.data.meshes.remove(me)


# --------------------------------------------------------------------------
# Hair (hair_generate, hair_interpolate): Blender's bundled hair node groups
# (Essentials asset file procedural_hair_node_assets.blend) used as black
# boxes: appended by name and wired into a small wrapper node tree through
# their public interface sockets. Their node trees are never opened.
# Timed: evaluating the hair object (depsgraph) and reading every point
# position (geometry nodes evaluate lazily, so reading forces the work).
# --------------------------------------------------------------------------

HAIR_ASSETS = "datafiles/assets/nodes/procedural_hair_node_assets.blend"


def hair_group(name):
    if name not in bpy.data.node_groups:
        ver = "%d.%d" % bpy.app.version[:2]
        path = os.path.join(os.path.dirname(bpy.app.binary_path), ver, HAIR_ASSETS)
        with bpy.data.libraries.load(path) as (src, dst):
            if name not in src.node_groups:
                raise ValueError("%s: no node group %r" % (path, name))
            dst.node_groups = [name]
    return bpy.data.node_groups[name]


def group_input(node, name, prefix=None):
    for sock in node.inputs:
        if sock.name == name and (prefix is None or sock.bl_idname.startswith(prefix)):
            return sock
    raise KeyError("%s has no input %r" % (node.name, name))


def hair_object_tree(name, build):
    """A hair curves object with a geometry nodes modifier whose tree
    `build(tree)` fills; it returns the socket that becomes the output."""
    ob = bpy.data.objects.new(name, bpy.data.hair_curves.new(name))
    bpy.context.scene.collection.objects.link(ob)
    tree = bpy.data.node_groups.new(name + "_bench", "GeometryNodeTree")
    tree.interface.new_socket("Geometry", in_out="INPUT", socket_type="NodeSocketGeometry")
    tree.interface.new_socket("Geometry", in_out="OUTPUT", socket_type="NodeSocketGeometry")
    tree.nodes.new("NodeGroupInput")
    out = tree.nodes.new("NodeGroupOutput")
    tree.links.new(build(tree), out.inputs[0])
    mod = ob.modifiers.new("hair", "NODES")
    mod.node_group = tree
    return ob


def group_node(tree, group_name):
    g = tree.nodes.new("GeometryNodeGroup")
    g.node_tree = hair_group(group_name)
    return g


def hair_object(name, group_name, wire):
    """A hair curves object whose geometry nodes modifier runs `group_name`;
    `wire(tree, group_node)` sets its inputs and returns the output socket."""
    return hair_object_tree(name, lambda tree: wire(tree, group_node(tree, group_name)))


def apply_hair_modifier(ob):
    for o in bpy.context.scene.objects:
        o.select_set(False)
    ob.select_set(True)
    bpy.context.view_layer.objects.active = ob
    bpy.ops.object.modifier_apply(modifier="hair")


def static_positions(ob):
    cv = ob.data
    pos = np.empty(len(cv.points) * 3, dtype=np.float32)
    cv.attributes["position"].data.foreach_get("vector", pos)
    return curve_offsets(cv), pos


def remove_hair_object(ob):
    tree = ob.modifiers[0].node_group if ob.modifiers else None
    data = ob.data
    bpy.data.objects.remove(ob, do_unlink=True)
    if data is not None and data.users == 0:
        bpy.data.hair_curves.remove(data)
    if tree is not None and tree.users == 0:
        bpy.data.node_groups.remove(tree)


def evaluated_curves(ob):
    """Evaluates `ob` and reads every point position (the forced work)."""
    ob.update_tag()
    dg = bpy.context.evaluated_depsgraph_get()
    cv = ob.evaluated_get(dg).data
    pos = np.empty(len(cv.points) * 3, dtype=np.float32)
    cv.attributes["position"].data.foreach_get("vector", pos)
    return cv, pos


def curve_offsets(cv):
    off = np.empty(len(cv.curves) + 1, dtype=np.int32)
    cv.curve_offset_data.foreach_get("value", off)
    return off


def write_curvefile(path, offsets, pos):
    """.mfhc: crates/meshforge-bench/src/curvefile.rs."""
    n = len(offsets) - 1
    with open(path, "wb") as f:
        f.write(b"MFHC" + struct.pack("<III", 1, n, len(pos) // 3))
        f.write(np.asarray(offsets, dtype="<u4").tobytes())
        f.write(np.asarray(pos, dtype="<f4").tobytes())


def curve_counts(cv):
    pts, n = len(cv.points), len(cv.curves)
    return {"verts": pts, "edges": pts - n, "faces": n}


def density_map_weight(kind, co):
    """Painted density maps of the hair cases (meshforge-bench/src/hair.rs
    computes the same weights): `half_y` = clamp(0.5 + 0.5 y, 0, 1)."""
    if kind == "half_y":
        return min(max(0.5 + 0.5 * co[1], 0.0), 1.0)
    raise ValueError("unknown density_map %r" % kind)


U_WAVE = [0.0, 0.25, 0.5, 1.0, 1.0, 0.5, 0.25, 0.0]


def u_wave_setup(me):
    """The `u_wave` density texture of the hair cases (meshforge-bench/src/hair.rs
    builds the same): an 8 x 1 grey float image, Non-Color, and a UV layer
    whose every corner has u = atan2(z, x) / 2 pi + 0.5 of its vertex (v = 0.5;
    the image is constant along v, so Blender's v-up UVs read the same)."""
    img = bpy.data.images.new("u_wave", len(U_WAVE), 1, alpha=False, float_buffer=True)
    img.colorspace_settings.name = "Non-Color"
    px = []
    for x in U_WAVE:
        px += [x, x, x, 1.0]
    img.pixels.foreach_set(px)
    layer = me.uv_layers.new(name="UVMap")
    co = np.empty(len(me.vertices) * 3, dtype=np.float64)
    me.vertices.foreach_get("co", co)
    co = co.reshape(-1, 3)
    u = (np.arctan2(co[:, 2], co[:, 0]) / (2.0 * np.pi) + 0.5).astype(np.float32)
    lv = np.empty(len(me.loops), dtype=np.int32)
    me.loops.foreach_get("vertex_index", lv)
    uv = np.empty((len(me.loops), 2), dtype=np.float32)
    uv[:, 0] = u[lv]
    uv[:, 1] = 0.5
    layer.data.foreach_set("uv", uv.ravel())
    return img


class HairGenerate:
    impl = ("Generate Hair Curves node group (Essentials assets) on a hair curves object, "
            "evaluated + every point position read")

    def __init__(self, base, case):
        p = case["op_params"]
        self.p = p
        self.surface = new_object("surface", base)
        self.area = sum(f.area for f in base.polygons)
        if p.get("density_map"):
            # A painted density map: a vertex group on the surface (untimed),
            # read by a Named Attribute node into Density Mask.
            vg = self.surface.vertex_groups.new(name="density_map")
            for v in base.vertices:
                vg.add([v.index], density_map_weight(p["density_map"], v.co), "REPLACE")
        self.image = None
        if p.get("density_texture"):
            # A texture density map (untimed setup): the image and a UV layer
            # on the surface, read by Image Texture into Density Mask.
            if p["density_texture"] != "u_wave":
                raise ValueError("unknown density_texture %r" % p["density_texture"])
            self.image = u_wave_setup(self.surface.data)

    def _wire(self, count):
        def wire(tree, g):
            group_input(g, "Surface", "NodeSocketObject").default_value = self.surface
            group_input(g, "Density").default_value = count / self.area
            group_input(g, "Hair Length").default_value = float(self.p.get("length", 0.1))
            group_input(g, "Control Points").default_value = int(self.p.get("points", 8))
            group_input(g, "Viewport Amount").default_value = 1.0
            group_input(g, "Seed").default_value = int(self.p.get("seed", 1))
            if self.p.get("density_map"):
                na = tree.nodes.new("GeometryNodeInputNamedAttribute")
                na.data_type = "FLOAT"
                na.inputs["Name"].default_value = "density_map"
                tree.links.new(na.outputs["Attribute"], group_input(g, "Density Mask"))
            if self.image is not None:
                na = tree.nodes.new("GeometryNodeInputNamedAttribute")
                na.data_type = "FLOAT_VECTOR"
                na.inputs["Name"].default_value = "UVMap"
                tex = tree.nodes.new("GeometryNodeImageTexture")
                tex.interpolation = "Linear"
                tex.extension = "REPEAT"
                tex.inputs["Image"].default_value = self.image
                tree.links.new(na.outputs["Attribute"], tex.inputs["Vector"])
                tree.links.new(tex.outputs["Color"], group_input(g, "Density Mask"))
            return g.outputs["Curves"]
        return wire

    def prepare(self, i):
        self.obj = hair_object("hair", "Generate Hair Curves", self._wire(float(self.p["count"])))

    def run(self):
        self.cv, self.pos = evaluated_curves(self.obj)

    def dump(self, path):
        write_curvefile(path[:-len(".mfbq")] + ".mfhc", curve_offsets(self.cv), self.pos)

    def finish(self):
        c = curve_counts(self.cv)
        self.cv = self.pos = None
        remove_hair_object(self.obj)
        return c, {}

    def close(self):
        remove_object(self.surface)


class HairInterpolate(HairGenerate):
    impl = ("Interpolate Hair Curves node group (Essentials assets) from applied Generate Hair "
            "Curves guides, evaluated + every point position read")

    def __init__(self, base, case):
        super().__init__(base, case)
        # Guides: generated once, applied (static input, untimed).
        self.guides = hair_object("guides", "Generate Hair Curves",
                                  self._wire(float(self.p["guides_count"])))
        apply_hair_modifier(self.guides)
        self.guides_count = len(self.guides.data.curves)

    def prepare(self, i):
        p = self.p

        def wire(tree, g):
            info = tree.nodes.new("GeometryNodeObjectInfo")
            info.inputs["Object"].default_value = self.guides
            tree.links.new(info.outputs["Geometry"], group_input(g, "Geometry"))
            group_input(g, "Surface", "NodeSocketObject").default_value = self.surface
            group_input(g, "Density").default_value = float(p["count"]) / self.area
            group_input(g, "Interpolation Guides").default_value = int(p.get("guides", 4))
            group_input(g, "Follow Surface Normal").default_value = bool(p.get("follow_normal", True))
            group_input(g, "Part by Mesh Islands").default_value = bool(p.get("part_by_islands", True))
            group_input(g, "Viewport Amount").default_value = 1.0
            group_input(g, "Seed").default_value = int(p.get("seed", 1)) + 1
            return g.outputs["Geometry"]
        self.obj = hair_object("children", "Interpolate Hair Curves", wire)

    def dump(self, path):
        super().dump(path)
        write_curvefile(path[:-len(".mfbq")] + ".guides.mfhc", *static_positions(self.guides))

    def finish(self):
        c, _ = super().finish()
        return c, {"guides": self.guides_count}

    def close(self):
        remove_hair_object(self.guides)
        super().close()
class HairRibbons:
    """hair_cards: Blender has no strand-to-card clustering, so the closest
    built-in path is one flat ribbon per strand: a Curves (hair) object of
    the strands_ball strands with a geometry-nodes modifier Curve to Mesh +
    Curve Line profile (width = the strand's root diameter, no caps).
    Timed: depsgraph evaluation + reading the evaluated mesh. Building
    the curves datablock and the node group is untimed (Object.evaluated_geometry
    gives the mesh; Curves objects have no new_from_object path). Note the different
    output: one ribbon per strand vs clustered cards (README "Hair")."""
    impl = ("hair curves + GN Curve to Mesh (Curve Line profile, ribbon per "
            "strand) evaluated, mesh read from Object.evaluated_geometry()")

    def __init__(self, base, case):
        ip = case["input"]["params"]
        self.points = max(2, int(ip["points"]))
        self.pos = strands_ball(ip["strands"], ip["points"], ip["clumps"])
        self.n = len(self.pos) // self.points
        w = float(case["op_params"].get("ribbon_width", 0.00008))
        ng = bpy.data.node_groups.new("ribbons", "GeometryNodeTree")
        ng.interface.new_socket("Geometry", in_out="INPUT", socket_type="NodeSocketGeometry")
        ng.interface.new_socket("Geometry", in_out="OUTPUT", socket_type="NodeSocketGeometry")
        gi = ng.nodes.new("NodeGroupInput")
        go = ng.nodes.new("NodeGroupOutput")
        c2m = ng.nodes.new("GeometryNodeCurveToMesh")
        line = ng.nodes.new("GeometryNodeCurvePrimitiveLine")
        line.inputs["Start"].default_value = (-w / 2, 0.0, 0.0)
        line.inputs["End"].default_value = (w / 2, 0.0, 0.0)
        ng.links.new(gi.outputs[0], c2m.inputs["Curve"])
        ng.links.new(line.outputs[0], c2m.inputs["Profile Curve"])
        ng.links.new(c2m.outputs[0], go.inputs[0])
        self.ng = ng

    def prepare(self, i):
        cv = bpy.data.hair_curves.new("strands")
        cv.add_curves([self.points] * self.n)
        cv.position_data.foreach_set("vector", self.pos.ravel())
        # Polylines through the points (hair curves default to Catmull-Rom,
        # which would evaluate 12 points per segment).
        cv.set_types(type="POLY")
        self.obj = new_object("strands", cv)
        mod = self.obj.modifiers.new("ribbons", "NODES")
        mod.node_group = self.ng
        self.out = None

    def run(self):
        dg = bpy.context.evaluated_depsgraph_get()
        dg.update()
        # A Curves object has no mesh data to convert: read the evaluated
        # geometry set's mesh (the modifier's output) instead.
        self.geo = self.obj.evaluated_get(dg).evaluated_geometry()
        self.out = self.geo.mesh
        _ = len(self.out.polygons)

    def dump(self, path):
        write_meshfile(path, self.out)

    def finish(self):
        c = mesh_counts(self.out)
        extra = {"strands": self.n, "points_per_strand": self.points,
                 "triangles": 2 * len(self.out.polygons)}
        cv = self.obj.data
        bpy.data.objects.remove(self.obj, do_unlink=True)
        bpy.data.hair_curves.remove(cv)
        self.out = self.geo = None
        return c, extra


def strand_tubes(pos, points, sides, r0, r1):
    """Closed-ring tubes (`sides`-gon cross sections, radius r0 at the root
    to r1 at the tip, no caps) around each polyline of `pos` ([n*points, 3]),
    as (positions, face sizes, corners) for build_mesh. Cycles bakes only
    from meshes, so strands are given to it as tubes."""
    n = len(pos) // points
    P = pos.reshape(n, points, 3).astype(np.float64)
    t = np.zeros_like(P)
    t[:, 1:-1] = P[:, 2:] - P[:, :-2]
    t[:, 0] = P[:, 1] - P[:, 0]
    t[:, -1] = P[:, -1] - P[:, -2]
    t /= np.maximum(np.linalg.norm(t, axis=2, keepdims=True), 1e-30)
    a = np.where(np.abs(t[:, :, :1]) < 0.9, np.array([1.0, 0.0, 0.0]), np.array([0.0, 1.0, 0.0]))
    u = np.cross(t, a)
    u /= np.maximum(np.linalg.norm(u, axis=2, keepdims=True), 1e-30)
    v = np.cross(t, u)
    f = np.arange(points, dtype=np.float64) / (points - 1)
    r = (r0 + (r1 - r0) * f)[None, :, None, None]
    ang = 2.0 * np.pi * np.arange(sides) / sides
    ring = np.cos(ang)[None, None, :, None] * u[:, :, None, :] + np.sin(ang)[None, None, :, None] * v[:, :, None, :]
    verts = (P[:, :, None, :] + r * ring).reshape(-1, 3)
    # Quads between ring k and k+1 of each strand.
    s_, k_, j_ = np.meshgrid(np.arange(n), np.arange(points - 1), np.arange(sides), indexing="ij")
    base = (s_ * points + k_) * sides
    j1 = (j_ + 1) % sides
    quads = np.stack([base + j_, base + j1, base + sides + j1, base + sides + j_], axis=-1).reshape(-1, 4)
    return verts.astype(np.float32), np.full(len(quads), 4, dtype=np.int32), quads.ravel().astype(np.int32)


def near_strands(P, me, mw, reach):
    """Indices of the strands (P: [n, points, 3], Blender space) with a
    segment whose box comes within `reach` of a triangle's box of mesh `me`
    (object matrix `mw`): conservative, every strand a bake ray from those
    triangles could hit is kept. Untimed."""
    me.calc_loop_triangles()
    nt = len(me.loop_triangles)
    tri = np.zeros(nt * 3, dtype=np.int64)
    me.loop_triangles.foreach_get("vertices", tri)
    co = np.zeros(len(me.vertices) * 3, dtype=np.float64)
    me.vertices.foreach_get("co", co)
    co = co.reshape(-1, 3) @ mw[:3, :3].T + mw[:3, 3]
    t = co[tri.reshape(-1, 3)]
    tmin, tmax = t.min(axis=1) - reach, t.max(axis=1) + reach
    a, b = P[:, :-1, :], P[:, 1:, :]
    smin = np.minimum(a, b).reshape(-1, 3)
    smax = np.maximum(a, b).reshape(-1, 3)
    hit = np.zeros(len(smin), dtype=bool)
    for i in range(0, nt, 32):
        lo, hi = tmin[i:i + 32], tmax[i:i + 32]
        m = np.all(smin[:, None, :] <= hi[None, :, :], axis=2) & np.all(smax[:, None, :] >= lo[None, :, :], axis=2)
        hit |= m.any(axis=1)
    return np.nonzero(hit.reshape(P.shape[0], P.shape[1] - 1).any(axis=1))[0]


class HairCardsBake:
    """hair_cards_bake: the strands baked onto hair cards. Blender's path is
    a Cycles bake, selected to active: the strands (strands_ball, as closed
    `tube_sides`-gon tubes with the strands' tapering radius: Cycles bakes
    only from meshes) selected, our finest card level (the input GLB that
    `meshforge-bench --write-inputs` writes, imported untimed) active, an
    EMIT bake of white emission into one image texture (`size`, margin 0,
    cage_extrusion `extrusion`, max_ray_distance `max_ray_distance`, one
    sample). The red channel is the coverage map. Cycles bakes one ray per
    texel centre (more samples change nothing), so the 1x map is 0 or 1 per
    texel; `supersample` s bakes an s-times wider and taller image instead
    and box-averages each s x s block (untimed) into fractional coverage
    at `size`. With `blender_cards_per_cell` k the input GLB holds only the
    k cards per atlas cell our bake uses (most strands first): the active
    object a careful user would bake, instead of every card sharing the
    cell (each overwriting the last). Timed: the bake operator (scene sync,
    BVH build and the bake)."""
    impl = ("bpy.ops.object.bake(type='EMIT', use_selected_to_active=True) of strand tubes "
            "onto the card mesh (imported GLB), Cycles CPU, one sample")
    channels = 1

    def __init__(self, base, case):
        d = bench_inputs_dir()
        path = bench_input_file(case["name"] + ".glb")
        self.sha = sha256_file(path)
        p = case["op_params"]
        size = p.get("size", [1024, 512])
        self.w, self.h = int(size[0]), int(size[1])
        self.ss = max(1, int(p.get("supersample", 1)))
        self.extrusion = float(p.get("extrusion", 0.02))
        self.max_dist = float(p.get("max_ray_distance", 0.04))
        # None: every card (each cell baked from all the cards sharing it);
        # k: the input GLB holds only the k cards per cell our bake uses.
        self.per_cell = p.get("blender_cards_per_cell")
        sc = bpy.context.scene
        sc.render.engine = "CYCLES"
        sc.cycles.device = "CPU"
        sc.cycles.samples = 1
        sc.cycles.use_adaptive_sampling = False
        sc.cycles.use_denoising = False
        t = blender_argv_threads()
        if t:
            sc.render.threads_mode = "FIXED"
            sc.render.threads = t
        before = set(bpy.data.objects)
        iprops = bpy.ops.import_scene.gltf.get_rna_type().properties.keys()
        bpy.ops.import_scene.gltf(**{k: v for k, v in {"filepath": path}.items() if k in iprops})
        cards = [o for o in bpy.data.objects if o not in before and o.type == "MESH"]
        if len(cards) != 1:
            raise RuntimeError("cards GLB import made %d mesh objects" % len(cards))
        self.cards = cards[0]
        me = self.cards.data
        if not me.uv_layers:
            raise RuntimeError("cards GLB has no UVs")
        self.img = bpy.data.images.new("hair_bake", self.w * self.ss, self.h * self.ss, alpha=False,
                                       float_buffer=True, is_data=True)
        self.img.colorspace_settings.name = "Non-Color"
        mat = bpy.data.materials.new("hair_bake")
        mat.use_nodes = True
        node = mat.node_tree.nodes.new("ShaderNodeTexImage")
        node.image = self.img
        mat.node_tree.nodes.active = node
        me.materials.clear()
        me.materials.append(mat)
        ip = case["input"]["params"]
        pts = max(2, int(ip["points"]))
        pos = strands_ball(ip["strands"], ip["points"], ip["clumps"])
        # strands_ball is glTF space (Y up); the glTF importer turns the
        # cards into Blender space (Z up): (x, y, z) -> (x, -z, y). Put the
        # strands in the same space.
        pos = np.stack([pos[:, 0], -pos[:, 2], pos[:, 1]], axis=1).astype(np.float32)
        cv = np.zeros(len(me.vertices) * 3, dtype=np.float64)
        me.vertices.foreach_get("co", cv)
        cv = cv.reshape(-1, 3)
        mw = np.array(self.cards.matrix_world, dtype=np.float64)
        cv = cv @ mw[:3, :3].T + mw[:3, 3]
        self.card_bbox = [cv.min(axis=0).tolist(), cv.max(axis=0).tolist()]
        self.strand_bbox = [pos.min(axis=0).tolist(), pos.max(axis=0).tolist()]
        # Untimed axis check: the cards must sit on their strands. The median
        # distance from a card vertex (up to 4,096 sampled evenly) to the
        # nearest strand point must be under a quarter of the cage
        # (extrusion) and under a quarter of the same distance with the
        # Y-up/Z-up swap undone. (A box overlap test passed with the swap
        # wrong, and a simulation of the old bug gave 0.0132, under the cage.)
        from mathutils.kdtree import KDTree
        kd = KDTree(len(pos))
        for i, q in enumerate(pos.astype(np.float64)):
            kd.insert(q, i)
        kd.balance()
        step = max(1, len(cv) // 4096)
        samp = cv[::step]
        d_now = float(np.median([kd.find(q)[2] for q in samp]))
        swapped = np.stack([samp[:, 0], -samp[:, 2], samp[:, 1]], axis=1)
        d_swap = float(np.median([kd.find(q)[2] for q in swapped]))
        self.axis_check = {"median_card_to_strand": d_now, "median_with_swap_undone": d_swap, "cage": self.extrusion}
        if not (d_now < 0.25 * self.extrusion and d_now < 0.25 * d_swap):
            raise RuntimeError("axis check failed: median card-to-strand distance %.4g, needs < 0.25 x cage %.4g and < 0.25 x %.4g (swap undone)"
                               % (d_now, self.extrusion, d_swap))
        # Which strands become tubes: "all" (default), "members" (the kept
        # cards' own strands: <case>.strands from --write-inputs, u32 LE) or
        # "near" (strands with a segment within `blender_cull_reach`, default
        # extrusion + max_ray_distance, of a card triangle's box: the only
        # ones a bake ray can reach).
        mode = p.get("blender_strands", "all")
        n_all = len(pos) // pts
        P = pos.reshape(n_all, pts, 3)
        if mode == "members":
            sp = os.path.join(d, case["name"] + ".strands")
            keep = np.fromfile(sp, dtype="<u4").astype(np.int64)
        elif mode == "near":
            reach = float(p.get("blender_cull_reach", self.extrusion + self.max_dist))
            keep = near_strands(P, me, mw, reach + float(p.get("radius_root", 0.00004)))
        elif mode == "all":
            keep = np.arange(n_all)
        else:
            raise RuntimeError("blender_strands: unknown mode %r" % mode)
        if keep.size == 0:
            raise RuntimeError("blender_strands %s keeps no strands" % mode)
        self.strands_mode, self.strands_used = mode, int(keep.size)
        pos = P[keep].reshape(-1, 3)
        r0, r1 = float(p.get("radius_root", 0.00004)), float(p.get("radius_tip", 0.00001))
        tv, ts, tc = strand_tubes(pos, pts, int(p.get("tube_sides", 6)), r0, r1)
        tm = build_mesh("strand_tubes", tv, ts, tc)
        em = bpy.data.materials.new("strand_emit")
        em.use_nodes = True
        nt = em.node_tree
        out = next(x for x in nt.nodes if x.type == "OUTPUT_MATERIAL")
        e = nt.nodes.new("ShaderNodeEmission")
        e.inputs["Color"].default_value = (1.0, 1.0, 1.0, 1.0)
        e.inputs["Strength"].default_value = 1.0
        nt.links.new(e.outputs["Emission"], out.inputs["Surface"])
        tm.materials.append(em)
        self.tubes = bpy.data.objects.new("strand_tubes", tm)
        sc.collection.objects.link(self.tubes)
        self.tube_faces = len(tm.polygons)
        self.cold_ms = None

    def prepare(self, i):
        for o in bpy.context.scene.objects:
            o.select_set(o is self.cards or o is self.tubes)
        bpy.context.view_layer.objects.active = self.cards

    def run(self):
        t = time.perf_counter()
        bpy.ops.object.bake(type="EMIT", target="IMAGE_TEXTURES", margin=0, use_clear=True,
                            use_selected_to_active=True, cage_extrusion=self.extrusion,
                            max_ray_distance=self.max_dist)
        if self.cold_ms is None:
            self.cold_ms = (time.perf_counter() - t) * 1000.0

    def coverage(self):
        s, w, h = self.ss, self.w, self.h
        px = np.zeros(w * s * h * s * 4, dtype=np.float32)
        self.img.pixels.foreach_get(px)
        # Blender's row 0 is the bottom; flip to top-down rows (glTF v).
        r = px.reshape(h * s, w * s, 4)[::-1, :, 0]
        # Supersampled: the mean of each s x s block (untimed).
        return r.reshape(h, s, w, s).mean(axis=(1, 3)).astype(np.float32)

    def dump(self, path):
        a = self.coverage()
        with open(path[:-len(".mfbq")] + ".f32", "wb") as f:
            f.write(np.array([self.w, self.h, 1], dtype="<u4").tobytes())
            f.write(a.astype("<f4").tobytes())
            f.write(np.zeros(self.w * self.h, dtype=np.uint8).tobytes())

    def finish(self):
        a = self.coverage()
        # The output is a coverage map: counts are its texels (as faces) on
        # both sides, not the card mesh (the careful rows bake onto a subset).
        return {"verts": 0, "edges": 0, "faces": self.w * self.h}, {
            "active_card_counts": mesh_counts(self.cards.data),
            "cold_ms": self.cold_ms, "width": self.w, "height": self.h, "supersample": self.ss,
            "baked_size": [self.w * self.ss, self.h * self.ss], "input_sha256": self.sha,
            "tube_faces": self.tube_faces, "covered_texels": int((a > 0).sum()),
            "mean_alpha": float(a.mean()),
            "cards_per_cell": self.per_cell, "strands_mode": self.strands_mode,
            "strands_used": self.strands_used, "card_bbox": self.card_bbox, "strand_bbox": self.strand_bbox, "axis_check": self.axis_check,
        }


# Grooming steps -> (node group, input sockets). Blender's Generate Hair
# Curves has no length randomness, so groom inputs are equal-length strands.
def groom_step(tree, src, st):
    op = st["op"]
    if op == "trim":
        g = group_node(tree, "Trim Hair Curves")
        group_input(g, "Replace Length").default_value = True
        group_input(g, "Length").default_value = float(st["length"])
    elif op == "smooth":
        g = group_node(tree, "Smooth Hair Curves")
        group_input(g, "Iterations").default_value = int(st.get("iterations", 10))
        group_input(g, "Weight").default_value = float(st.get("weight", 0.5))
        group_input(g, "Amount").default_value = 1.0
        group_input(g, "Preserve Length").default_value = True
    elif op == "straighten":
        g = group_node(tree, "Straighten Hair Curves")
        group_input(g, "Amount").default_value = float(st.get("amount", 1.0))
        group_input(g, "Preserve Length").default_value = True
    elif op == "clump":
        g = group_node(tree, "Clump Hair Curves")
        group_input(g, "Guide Distance").default_value = float(st.get("guide_distance", 0.1))
        group_input(g, "Existing Guide Map").default_value = False
        group_input(g, "Factor").default_value = float(st.get("factor", 1.0))
        group_input(g, "Shape").default_value = 0.5
        group_input(g, "Preserve Length").default_value = False
    elif op == "frizz":
        g = group_node(tree, "Frizz Hair Curves")
        group_input(g, "Distance").default_value = float(st.get("distance", 0.01))
        group_input(g, "Shape").default_value = 0.5
        group_input(g, "Cumulative Offset").default_value = True
        group_input(g, "Seed").default_value = 7
    else:
        raise ValueError("hair_groom: unknown step %r" % op)
    tree.links.new(src, group_input(g, "Geometry"))
    return g.outputs["Geometry"]


class HairGroom(HairGenerate):
    impl = "bundled hair node groups (Trim / Smooth / Straighten / Clump / Frizz) in sequence, evaluated + every point position read"

    def __init__(self, base, case):
        p = case["op_params"]
        self.p = p
        self.steps = p["steps"]
        self.impl = "%s (Essentials hair node groups), evaluated + every point position read" % " + ".join(
            {"trim": "Trim", "smooth": "Smooth", "straighten": "Straighten", "clump": "Clump",
             "frizz": "Frizz"}[s["op"]] + " Hair Curves" for s in self.steps)
        self.surface = new_object("surface", base)
        self.area = sum(f.area for f in base.polygons)
        inp = p["input"]
        frz = float(inp.get("frizz", 0.0))

        def build(tree):
            g = group_node(tree, "Generate Hair Curves")
            group_input(g, "Surface", "NodeSocketObject").default_value = self.surface
            group_input(g, "Density").default_value = float(inp["count"]) / self.area
            group_input(g, "Hair Length").default_value = float(inp.get("length", 0.1))
            group_input(g, "Control Points").default_value = int(inp.get("points", 8))
            group_input(g, "Viewport Amount").default_value = 1.0
            group_input(g, "Seed").default_value = int(p.get("seed", 1))
            out = g.outputs["Curves"]
            if frz > 0:
                out = groom_step(tree, out, {"op": "frizz", "distance": frz})
            return out
        self.input = hair_object_tree("groom_input", build)
        apply_hair_modifier(self.input)

    def prepare(self, i):
        def build(tree):
            info = tree.nodes.new("GeometryNodeObjectInfo")
            info.inputs["Object"].default_value = self.input
            out = info.outputs["Geometry"]
            for st in self.steps:
                out = groom_step(tree, out, st)
            return out
        self.obj = hair_object_tree("groomed", build)

    def dump(self, path):
        super().dump(path)
        write_curvefile(path[:-len(".mfbq")] + ".input.mfhc", *static_positions(self.input))

    def close(self):
        remove_hair_object(self.input)
        super().close()
class BakeAO:
    """bake_ao: Cycles AO bake (CPU, fixed samples, no adaptive sampling, no
    denoising, fixed seed) of the input with planar UVs and smooth shading
    into a float Non-Color image, margin EXTEND. The timed call is
    bpy.ops.object.bake(type='AO'); the first call (Cycles kernel load,
    scene sync) is also reported as extra.cold_ms."""
    impl = "bpy.ops.object.bake(type='AO', target='IMAGE_TEXTURES', margin_type='EXTEND'), Cycles CPU"
    channels = 1

    def __init__(self, base, case):
        p = case["op_params"]
        self.case = case
        self.size = int(p.get("size", 1024))
        self.samples = int(p.get("samples", 64))
        self.margin = int(p.get("margin", 16))
        sc = bpy.context.scene
        sc.render.engine = "CYCLES"
        sc.cycles.device = "CPU"
        sc.cycles.samples = self.samples
        sc.cycles.use_adaptive_sampling = False
        sc.cycles.use_denoising = False
        sc.cycles.seed = int(p.get("seed", 0))
        t = blender_argv_threads()
        if t:
            sc.render.threads_mode = "FIXED"
            sc.render.threads = t
        if sc.world is None:
            sc.world = bpy.data.worlds.new("World")
        sc.world.light_settings.distance = float(p.get("distance", 1.0))
        sc.render.bake.margin = self.margin
        sc.render.bake.margin_type = "EXTEND"
        ip = case["input"]["params"]
        me = base.copy()
        uv = me.uv_layers.new(name="UVMap")
        vi = np.zeros(len(me.loops), dtype=np.int32)
        me.loops.foreach_get("vertex_index", vi)
        if case["input"]["generator"] == "room":
            # Tile per quad in a G x G grid, inset by pad (meshforge's uv1 has 1 - v).
            nq = len(me.polygons)
            g = int(np.ceil(np.sqrt(nq)))
            pad = float(ip.get("pad", 0.1))
            k = np.repeat(np.arange(nq), 4)
            c = np.tile(np.arange(4), nq)
            st = np.array([(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)])[c]
            u = ((k % g) + pad + (1 - 2 * pad) * st[:, 0]) / g
            v = ((k // g) + pad + (1 - 2 * pad) * st[:, 1]) / g
            uvs = np.stack([u, 1.0 - v], axis=1)
        elif case["input"]["generator"] == "scene":
            # The scene's lightmap UV from scene_export.py (v up; meshforge's uv1 has 1 - v).
            uvs = load_scene(ip["name"])[3]
        elif case["input"]["generator"] == "torus_grid":
            # Grid indices: (i/n, j/m) (meshforge's uv0 has 1 - v).
            n, m = int(ip["n"]), int(ip["m"])
            uvs = np.stack([(vi % (n + 1)) / n, (vi // (n + 1)) / m], axis=1)
        else:
            size_m = float(ip.get("size", 2.0))
            co = np.zeros(len(me.vertices) * 3, dtype=np.float32)
            me.vertices.foreach_get("co", co)
            co = co.reshape(-1, 3)[vi]
            # Blender's v is up: v = (y + s/2) / s (meshforge's uv0 has 1 - v).
            uvs = np.stack([(co[:, 0] + size_m / 2) / size_m, (co[:, 1] + size_m / 2) / size_m], axis=1)
        uv.data.foreach_set("uv", uvs.astype(np.float32).ravel())
        # Smooth shading, except scenes: their OBJ shares vertices across
        # hard edges, and meshforge bakes them with face normals.
        smooth = case["input"]["generator"] != "scene"
        me.polygons.foreach_set("use_smooth", np.full(len(me.polygons), smooth, dtype=bool))
        me.update()
        self.img = bpy.data.images.new("bake", self.size, self.size, alpha=False, float_buffer=True, is_data=True)
        self.img.colorspace_settings.name = "Non-Color"
        mat = bpy.data.materials.new("bake")
        mat.use_nodes = True
        node = mat.node_tree.nodes.new("ShaderNodeTexImage")
        node.image = self.img
        node.select = True
        mat.node_tree.nodes.active = node
        self.setup_material(mat, case)
        me.materials.append(mat)
        self.extra_objects = self.make_extra_objects(case)
        self.obj = new_object("bake", me)
        self.cold_ms = None

    def make_extra_objects(self, case):
        return []

    def setup_material(self, mat, case):
        pass

    def prepare(self, i):
        for o in bpy.context.scene.objects:
            o.select_set(o is self.obj or o in self.extra_objects)
        bpy.context.view_layer.objects.active = self.obj

    def bake(self):
        bpy.ops.object.bake(type="AO", target="IMAGE_TEXTURES", margin=self.margin,
                            margin_type="EXTEND", use_clear=True, use_selected_to_active=False)

    def run(self):
        t = time.perf_counter()
        self.bake()
        if self.cold_ms is None:
            self.cold_ms = (time.perf_counter() - t) * 1000.0

    def pixels(self):
        px = np.zeros(self.size * self.size * 4, dtype=np.float32)
        self.img.pixels.foreach_get(px)
        # Blender's row 0 is the bottom; flip to meshforge's top-down rows.
        px = px.reshape(self.size, self.size, 4)[::-1, :, :self.channels]
        return px.copy()

    def dump(self, path):
        a = self.pixels()
        with open(path[:-len(".mfbq")] + ".f32", "wb") as f:
            f.write(np.array([self.size, self.size, self.channels], dtype="<u4").tobytes())
            f.write(a.astype("<f4").tobytes())
            f.write(np.zeros(self.size * self.size, dtype=np.uint8).tobytes())

    def finish(self):
        a = self.pixels()
        return mesh_counts(self.obj.data), {
            "cold_ms": self.cold_ms, "width": self.size, "height": self.size,
            "samples": self.samples, "margin": self.margin, "mean_all": float(a.mean()),
        }


class BakeNormal(BakeAO):
    """bake_normal: Cycles NORMAL bake, selected to active: the high terrain
    (op_params.high, smooth shaded, built untimed) selected, the low input
    active, cage_extrusion = extrusion, max_ray_distance = max_distance,
    normal_space TANGENT or OBJECT (+X +Y +Z swizzle)."""
    impl = ("bpy.ops.object.bake(type='NORMAL', use_selected_to_active=True, cage_extrusion, "
            "max_ray_distance, margin_type='EXTEND'), Cycles CPU")
    channels = 3

    def make_extra_objects(self, case):
        p = case["op_params"]
        h = p["high"]
        size_m = float(case["input"]["params"].get("size", 2.0))
        pos, sizes, corners = gen_terrain(int(h["n"]), size_m, float(h.get("amp", 0.3)), float(h.get("detail", 0.0)))
        me = build_mesh("high", pos, sizes, corners)
        me.polygons.foreach_set("use_smooth", np.ones(len(me.polygons), dtype=bool))
        me.update()
        hi = bpy.data.objects.new("high", me)
        bpy.context.scene.collection.objects.link(hi)
        self.space = "OBJECT" if p.get("space") == "object" else "TANGENT"
        self.extrusion = float(p.get("extrusion", 0.05))
        self.max_distance = float(p.get("max_distance", 0.0))
        return [hi]

    def bake(self):
        bpy.ops.object.bake(type="NORMAL", target="IMAGE_TEXTURES", margin=self.margin,
                            margin_type="EXTEND", use_clear=True, use_selected_to_active=True,
                            cage_extrusion=self.extrusion, max_ray_distance=self.max_distance,
                            normal_space=self.space, normal_r="POS_X", normal_g="POS_Y", normal_b="POS_Z")


class BakeEmitOf(BakeAO):
    """Base for maps Blender bakes as EMIT of a shader value."""
    impl = "bpy.ops.object.bake(type='EMIT') of a shader value, Cycles CPU"

    def __init__(self, base, case):
        super().__init__(base, case)
        # One Cycles sample: Pointiness needs no sampling, and the AO node
        # traces its own `samples` rays.
        bpy.context.scene.cycles.samples = 1

    def value_socket(self, nt, case):
        raise NotImplementedError

    def setup_material(self, mat, case):
        nt = mat.node_tree
        out = next(n for n in nt.nodes if n.type == "OUTPUT_MATERIAL")
        em = nt.nodes.new("ShaderNodeEmission")
        nt.links.new(self.value_socket(nt, case), em.inputs["Color"])
        nt.links.new(em.outputs["Emission"], out.inputs["Surface"])

    def bake(self):
        bpy.ops.object.bake(type="EMIT", target="IMAGE_TEXTURES", margin=self.margin,
                            margin_type="EXTEND", use_clear=True, use_selected_to_active=False)


class BakePointiness(BakeEmitOf):
    """bake_curvature: EMIT bake of the Geometry node's Pointiness (Blender's
    per-vertex curvature approximation; there is no curvature bake type)."""
    impl = "bpy.ops.object.bake(type='EMIT') of Geometry.Pointiness, Cycles CPU"

    def value_socket(self, nt, case):
        return nt.nodes.new("ShaderNodeNewGeometry").outputs["Pointiness"]


class BakeAOInside(BakeEmitOf):
    """bake_thickness: EMIT bake of an Ambient Occlusion node with Inside and
    Only Local on (samples and distance from op_params), Blender's closest
    built-in to a thickness map."""
    impl = "bpy.ops.object.bake(type='EMIT') of AmbientOcclusion(inside, only_local), Cycles CPU"

    def value_socket(self, nt, case):
        p = case["op_params"]
        ao = nt.nodes.new("ShaderNodeAmbientOcclusion")
        ao.inside = True
        ao.only_local = True
        ao.samples = int(p.get("samples", 16))
        ao.inputs["Distance"].default_value = float(p.get("distance", 1.0))
        return ao.outputs["AO"]


class BakeLightmap(BakeAO):
    """bake_lightmap: Cycles DIFFUSE bake, Direct + Indirect, Color off
    (irradiance / pi), of the room: Diffuse BSDF of albedo op_params.albedo,
    flat shading, black world, no sample clamping, sun (angle 0) and point lights (radius 0)
    from op_params.lights, diffuse bounces = max bounces = op_params.bounces
    (other bounce types 0), samples per texel = op_params.samples."""
    impl = "bpy.ops.object.bake(type='DIFFUSE', pass_filter={'DIRECT','INDIRECT'}), Cycles CPU"
    channels = 3

    def setup_material(self, mat, case):
        p = case["op_params"]
        nt = mat.node_tree
        out = next(n for n in nt.nodes if n.type == "OUTPUT_MATERIAL")
        for n in list(nt.nodes):
            if n.type == "BSDF_PRINCIPLED":
                nt.nodes.remove(n)
        d = nt.nodes.new("ShaderNodeBsdfDiffuse")
        a = float(p.get("albedo", 0.8))
        d.inputs["Color"].default_value = (a, a, a, 1.0)
        d.inputs["Roughness"].default_value = 0.0
        nt.links.new(d.outputs["BSDF"], out.inputs["Surface"])

    def make_extra_objects(self, case):
        import mathutils
        p = case["op_params"]
        sc = bpy.context.scene
        b = int(p.get("bounces", 3))
        sc.cycles.max_bounces = b
        sc.cycles.diffuse_bounces = b
        sc.cycles.glossy_bounces = 0
        sc.cycles.transmission_bounces = 0
        sc.cycles.volume_bounces = 0
        sc.cycles.transparent_max_bounces = 0
        sc.cycles.caustics_reflective = False
        sc.cycles.caustics_refractive = False
        # Cycles clamps indirect samples at 10 by default (a biased firefly
        # filter); meshforge does not clamp, so compare unclamped.
        sc.cycles.sample_clamp_direct = 0.0
        sc.cycles.sample_clamp_indirect = 0.0
        w = sc.world
        w.use_nodes = True
        bg = next((n for n in w.node_tree.nodes if n.type == "BACKGROUND"), None)
        if bg is not None:
            bg.inputs["Strength"].default_value = 0.0
        objs = []
        for i, l in enumerate(p.get("lights", [])):
            if l["type"] == "sun":
                ld = bpy.data.lights.new("sun%d" % i, "SUN")
                ld.energy = float(l.get("strength", 1.0))
                ld.angle = 0.0
                ob = bpy.data.objects.new("sun%d" % i, ld)
                d = mathutils.Vector(l["direction"]).normalized()
                ob.rotation_euler = d.to_track_quat("-Z", "Y").to_euler()
            else:
                ld = bpy.data.lights.new("point%d" % i, "POINT")
                ld.energy = float(l.get("power", 100.0))
                ld.shadow_soft_size = 0.0
                ob = bpy.data.objects.new("point%d" % i, ld)
                ob.location = l["position"]
            sc.collection.objects.link(ob)
            objs.append(ob)
        return []

    def bake(self):
        bpy.ops.object.bake(type="DIFFUSE", pass_filter={"DIRECT", "INDIRECT"}, target="IMAGE_TEXTURES",
                            margin=self.margin, margin_type="EXTEND", use_clear=True,
                            use_selected_to_active=False)


OPS = {
    "extrude_faces": {"default": ExtrudeFacesEditMode, "bmesh": ExtrudeFaces},
    "subdivide_cc": {"default": SubdivideCC},
    "mirror": {"default": Mirror},
    "bevel": {"default": Bevel},
    "merge_by_distance": {"default": MergeByDistance},
    "vertex_normals": {"default": VertexNormals},
    "gltf_export": {"default": GltfExport},
    "uv_unwrap_pack": {"default": UvSmartProject, "angle_based": UvAngleBased},
    "uv_project_pack": {"default": UvSmartProject},
    "uv_seams_unwrap": {"default": UvSeamsUnwrap},
    "uv_pin_reunwrap": {"default": UvSeamsUnwrap},
    "uv_relax": {"default": UvMinimizeStretch},
    "uv_lightmap_pack": {"default": UvLightmapPack},
    "uv_align_rotation": {"default": UvAlignRotation},
    "uv_texel_equalise": {"default": UvAverageIslandsScale},
    "uv_udim_pack": {"default": UvPackUdim},
    "boolean": {"default": BooleanModifier, "exact": BooleanModifier, "fast": BooleanFast,
                "manifold": BooleanManifold},
    "decimate": {"default": Decimate},
    "revolve": {"default": Revolve},
    "loft": {"default": Loft},
    "sweep_pipe": {"default": CurvePipe},
    "helix_tube": {"default": CurvePipe},
    "text": {"default": Text},
    "array": {"default": ArrayMod},
    "stl_export": {"default": StlExport},
    "stl_import": {"default": StlImport},
    "cloth": {"default": Cloth},
    "hair_generate": {"default": HairGenerate},
    "hair_interpolate": {"default": HairInterpolate},
    "hair_groom": {"default": HairGroom},
    "hair_cards": {"default": HairRibbons},
    "hair_cards_bake": {"default": HairCardsBake},
    "hair_fur": {"default": HairGenerate},
    "gltf_roundtrip": {"default": GltfRoundtrip},
    "anim_import": {"default": AnimImport},
    "anim_export": {"default": AnimExport},
    "shape_key_blend": {"default": ShapeKeyBlend},
    "bake_ao": {"default": BakeAO},
    "bake_normal": {"default": BakeNormal},
    "bake_curvature": {"default": BakePointiness},
    "bake_thickness": {"default": BakeAOInside},
    "bake_lightmap": {"default": BakeLightmap},
}

# Procedural texture rows (bench-blender/tex_bake.py).
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import tex_bake  # noqa: E402

OPS["texture"] = {"default": tex_bake.TexBake}
# Everyday mesh-editing cases live in edit_bench.py (same driver, same rules).
import edit_bench  # noqa: E402

OPS.update(edit_bench.OPS)

# Shading / normals rows (bench-blender/normals_bench.py).
import normals_bench  # noqa: E402

OPS.update(normals_bench.OPS)

# Wave-2 edit rows (bench-blender/edit_b_bench.py).
import edit_b_bench  # noqa: E402

OPS.update(edit_b_bench.OPS)
GENERATORS.update(edit_b_bench.GENERATORS)

# Wave-6 edit rows (bench-blender/edit_c_bench.py).
import edit_c_bench  # noqa: E402

OPS.update(edit_c_bench.OPS)
GENERATORS.update(edit_c_bench.GENERATORS)

# Modifier-stack rows (bench-blender/modstack_bench.py).
import modstack_bench  # noqa: E402

OPS.update(modstack_bench.OPS)
GENERATORS.update(modstack_bench.GENERATORS)

# Shrinkwrap and wireframe modifier rows (bench-blender/modwrap_bench.py).
import modwrap_bench  # noqa: E402

OPS.update(modwrap_bench.OPS)

# Deform modifier rows (bench-blender/deform_bench.py).
import deform_bench  # noqa: E402

OPS.update(deform_bench.OPS)
GENERATORS.update(deform_bench.GENERATORS)

# Weight editing rows (bench-blender/rig_weights_bench.py).
import rig_weights_bench  # noqa: E402

OPS.update(rig_weights_bench.OPS)
GENERATORS.update(rig_weights_bench.GENERATORS)

# Weld, Smooth and Cast modifier rows (bench-blender/mod_weld_bench.py).
import mod_weld_bench  # noqa: E402

OPS.update(mod_weld_bench.OPS)
GENERATORS.update(mod_weld_bench.GENERATORS)


# --------------------------------------------------------------------------
# Driver
# --------------------------------------------------------------------------

def blender_argv_threads():
    """The -t/--threads value given to Blender itself (before '--')."""
    argv = sys.argv
    end = argv.index("--") if "--" in argv else len(argv)
    for k in range(end - 1):
        if argv[k] in ("-t", "--threads"):
            try:
                return int(argv[k + 1])
            except ValueError:
                return None
    return None


def script_args():
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    ap = argparse.ArgumentParser(prog="blender_bench.py")
    ap.add_argument("--cases", default=os.path.join(os.path.dirname(os.path.abspath(__file__)), "cases.json"))
    ap.add_argument("--case", action="append", help="case name; repeatable")
    ap.add_argument("--threads", type=int, default=None, help="must match blender -t; recorded")
    ap.add_argument("--repeat", type=int, default=None)
    ap.add_argument("--warmup", type=int, default=None)
    ap.add_argument("--impl", default="default", help="alternate Blender implementation, e.g. editmode")
    ap.add_argument("--out", default=None)
    ap.add_argument("--startup-ms", default=None, help="comma-separated wall times of 'blender -b --factory-startup --python-expr pass'")
    ap.add_argument("--list", action="store_true")
    ap.add_argument("--machine-out", default=None)
    ap.add_argument("--mesh-out", default=None, help="directory for the result meshes (bench-quality)")
    ap.add_argument("--mem-pass", action="store_true", help="child mode: one untimed op call per case, prints MEM <json>")
    ap.add_argument("--mem-setup", default=None, help="child mode: JSON probe results from the timing process")
    return ap.parse_args(argv)


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        h.update(f.read())
    return h.hexdigest()


def summarize(times):
    return {
        "min_ms": min(times),
        "median_ms": statistics.median(times),
        "mean_ms": statistics.fmean(times),
        "stdev_ms": statistics.stdev(times) if len(times) > 1 else 0.0,
    }


# --------------------------------------------------------------------------
# Memory pass (Linux): peak resident memory of the op itself. One extra,
# untimed repeat after all timed repeats, same method as meshforge-bench
# (README "Peak memory"): malloc_trim(0), prepare, reset the kernel's peak-RSS
# mark (write "5" to /proc/self/clear_refs), read VmRSS, run the op, read VmHWM.
# --------------------------------------------------------------------------

def _proc_status_kib(*keys):
    out = {}
    with open("/proc/self/status") as f:
        for line in f:
            k, _, v = line.partition(":")
            if k in keys:
                out[k] = int(v.split()[0])
    return out


def _malloc_trim():
    try:
        import ctypes
        ctypes.CDLL("libc.so.6").malloc_trim(0)
        return True
    except (OSError, AttributeError):
        return False


# Untimed probe results of the timing process, handed to the memory child
# (`--mem-setup`), for cases whose setup evaluates the op itself (text).
MEM_SETUP = {}


JEMALLOC_RESET = "dirty_decay_ms:0,muzzy_decay_ms:0"


def mem_pass(op, i):
    if not os.path.exists("/proc/self/status"):
        return {"status": "unsupported", "method": "none (no /proc)"}
    if hasattr(op, "keep_tail"):
        op.keep_tail = False
    op.prepare(i)
    gc.collect()
    trimmed = _malloc_trim()
    gc.disable()
    try:
        before = _proc_status_kib("VmHWM")
        try:
            with open("/proc/self/clear_refs", "w") as f:
                f.write("5")
            reset_ok = True
        except OSError:
            reset_ok = False
        rss0 = _proc_status_kib("VmRSS")["VmRSS"]
        op.run()
        after = _proc_status_kib("VmHWM", "VmRSS")
    finally:
        gc.enable()
    op.finish()
    peak = after["VmHWM"]
    return {
        "status": "ok" if (reset_ok or peak > before["VmHWM"]) else "unknown",
        "method": "linux-vmhwm-clear_refs" if reset_ok else "linux-vmhwm-noreset (lower bound)",
        "reset_ok": reset_ok,
        "malloc_trim": trimmed,
        "allocator_reset": "glibc malloc_trim(0)%s" % (
            " + jemalloc MALLOC_CONF=" + JEMALLOC_RESET if JEMALLOC_RESET in os.environ.get("MALLOC_CONF", "") else ""),
        "rss_before_kib": rss0,
        "peak_kib": peak,
        "rss_after_kib": after["VmRSS"],
        "op_peak_extra_kib": max(0, peak - rss0),
    }


def run_case(case, threads, repeat, warmup, impl_name, mesh_out=None):
    gen = GENERATORS[case["input"]["generator"]]
    t0 = time.perf_counter()
    pos, sizes, corners = gen(**case["input"]["params"])
    base = build_mesh(case["name"] + "_input", pos, sizes, corners)
    setup_ms = (time.perf_counter() - t0) * 1000.0
    input_counts = mesh_counts(base)

    impls = OPS[case["op"]]
    if impl_name not in impls:
        raise ValueError("op %s has no impl %r (have %s)" % (case["op"], impl_name, sorted(impls)))
    op = impls[impl_name](base, case)
    if hasattr(op, "mem_setup"):
        MEM_SETUP[case["name"]] = op.mem_setup()

    times = []
    out_counts, extra = None, {}
    for i in range(warmup + repeat):
        op.prepare(i)
        if hasattr(op, "keep_tail"):
            # Only the repeat whose result is dumped keeps its last frames.
            op.keep_tail = bool(mesh_out) and i == warmup + repeat - 1
        gc.collect()
        gc.disable()
        t = time.perf_counter()
        op.run()
        dt = (time.perf_counter() - t) * 1000.0
        gc.enable()
        if mesh_out and i == warmup + repeat - 1 and hasattr(op, "dump"):
            os.makedirs(mesh_out, exist_ok=True)
            op.dump(os.path.join(mesh_out, case["name"] + ".mfbq"))
        out_counts, extra = op.finish()
        if i >= warmup:
            times.append(dt)
    zeros = []
    if repeat and hasattr(op, "zero"):
        # The same operator with (as good as) nothing to do, on the same
        # mesh: what a call costs before its own work (README).
        for i in range(warmup + repeat):
            op.prepare_zero(i)
            gc.collect()
            gc.disable()
            t = time.perf_counter()
            op.zero()
            dt = (time.perf_counter() - t) * 1000.0
            gc.enable()
            op.finish_zero()
            if i >= warmup:
                zeros.append(dt)
    if hasattr(op, "close"):
        op.close()

    res = {
        "name": case["name"],
        "op": case["op"],
        "status": "ok",
        "impl": op.impl,
        "impl_variant": impl_name,
        "threads": threads,
        "warmup": warmup,
        "repeat": repeat,
        "setup_ms": setup_ms,
        "input_counts": input_counts,
        "output_counts": out_counts,
        "times_ms": times,
    }
    res.update(summarize(times))
    if zeros:
        res["zero_effect"] = {"what": op.zero_what, "median_ms": statistics.median(zeros), "times_ms": zeros}
        # What the operator returned, and how many of the mesh's own corners
        # got other UVs (UV operators; must be 0).
        if getattr(op, "zero_result", None):
            res["zero_effect"]["result"] = sorted(op.zero_result)[0]
        if getattr(op, "zero_touched", None) is not None:
            res["zero_effect"]["own_corners_changed"] = op.zero_touched
    if case.get("count_tolerance"):
        res["count_tolerance"] = case["count_tolerance"]
    exp = case.get("expect")
    if exp and "volume" in (extra or {}):
        # Boolean cases: closed output, volume within tolerance if pinned.
        ok = extra.get("closed") == exp.get("closed", extra.get("closed"))
        if exp.get("volume") is not None:
            ok = ok and abs(extra["volume"] - exp["volume"]) <= exp.get("volume_rel_tol", 1e-3) * abs(exp["volume"])
        res["expect_match"] = ok
    elif exp:
        res["expect_match"] = all(out_counts.get(k) == v for k, v in exp.items())
    if extra:
        res["extra"] = extra
    return res


def mem_child(case, impl_name="default"):
    """--mem-pass child: setup, then one untimed op call, measured."""
    gen = GENERATORS[case["input"]["generator"]]
    pos, sizes, corners = gen(**case["input"]["params"])
    base = build_mesh(case["name"] + "_input", pos, sizes, corners)
    del pos, sizes, corners
    op = OPS[case["op"]][impl_name](base, case)
    try:
        return mem_pass(op, 0)
    finally:
        if hasattr(op, "close"):
            op.close()


def spawn_mem_child(args, name, threads):
    """Runs the memory pass of one case in a fresh Blender process (README "Peak memory")."""
    cmd = [bpy.app.binary_path, "-b"] + (["-t", str(threads)] if threads else []) + [
        "--factory-startup", "--python", os.path.abspath(__file__), "--",
        "--cases", os.path.abspath(args.cases), "--case", name, "--mem-pass", "--impl", args.impl]
    if threads is not None:
        cmd += ["--threads", str(threads)]
    if name in MEM_SETUP:
        cmd += ["--mem-setup", json.dumps(MEM_SETUP[name])]
    # Blender links jemalloc, which keeps freed pages (10 s decay) where the
    # measured call would reuse them; the child (never the timing process)
    # returns them at once, as malloc_trim does for glibc on our side.
    env = dict(os.environ)
    env["MALLOC_CONF"] = ",".join(x for x in (env.get("MALLOC_CONF"), JEMALLOC_RESET) if x)
    try:
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=3600, env=env)
    except (OSError, subprocess.SubprocessError) as e:
        return {"status": "error", "error": "spawn: %r" % e}
    for line in p.stdout.splitlines():
        if line.startswith("MEM "):
            try:
                return json.loads(line[4:])
            except ValueError as e:
                return {"status": "error", "error": "bad MEM line: %r" % e}
    return {"status": "error", "error": "child exit %s: %s" % (p.returncode, (p.stderr or p.stdout)[-300:])}


def machine_info():
    info = {
        "hostname": socket.gethostname(),
        "os": platform.system(),
        "kernel": platform.release(),
        "machine": platform.machine(),
        "logical_cpus": os.cpu_count(),
        "blender_version": bpy.app.version_string,
        "blender_build_hash": bpy.app.build_hash.decode() if isinstance(bpy.app.build_hash, bytes) else str(bpy.app.build_hash),
        "python": platform.python_version(),
    }
    sysname = platform.system()
    try:
        if sysname == "Linux":
            model, phys = None, set()
            with open("/proc/cpuinfo") as f:
                cur = {}
                for line in f:
                    if ":" in line:
                        k, v = [x.strip() for x in line.split(":", 1)]
                        cur[k] = v
                        if k == "model name" and model is None:
                            model = v
                    elif cur:
                        phys.add((cur.get("physical id"), cur.get("core id")))
                        cur = {}
                if cur:
                    phys.add((cur.get("physical id"), cur.get("core id")))
            info["cpu_model"] = model
            info["physical_cores"] = len(phys) if phys and None not in next(iter(phys)) else None
            with open("/proc/meminfo") as f:
                for line in f:
                    if line.startswith("MemTotal:"):
                        info["ram_bytes"] = int(line.split()[1]) * 1024
            info["os_release"] = platform.freedesktop_os_release().get("PRETTY_NAME")
        elif sysname == "Darwin":
            def sysctl(k):
                return subprocess.run(["sysctl", "-n", k], capture_output=True, text=True).stdout.strip()
            info["cpu_model"] = sysctl("machdep.cpu.brand_string")
            info["physical_cores"] = int(sysctl("hw.physicalcpu"))
            info["performance_cores"] = int(sysctl("hw.perflevel0.physicalcpu") or 0) or None
            info["ram_bytes"] = int(sysctl("hw.memsize"))
            info["os_release"] = "macOS " + platform.mac_ver()[0]
    except Exception as e:  # machine info is best effort
        info["machine_info_error"] = repr(e)
    return info


def merge_out(path, header, case_result):
    doc = None
    if os.path.exists(path):
        try:
            with open(path) as f:
                doc = json.load(f)
            if doc.get("schema") != SCHEMA:
                doc = None
        except (OSError, ValueError):
            doc = None
    if doc is None:
        doc = dict(header)
        doc["cases"] = []
    else:
        for k, v in header.items():
            if k not in ("startup_ms",) or v is not None:
                doc[k] = v
    doc["cases"] = [c for c in doc["cases"] if c.get("name") != case_result["name"]] + [case_result]
    tmp = path + ".tmp"
    with open(tmp, "w") as f:
        json.dump(doc, f, indent=2)
    os.replace(tmp, path)


def main():
    global CASES_PATH, CURRENT_CASE
    args = script_args()
    CASES_PATH = args.cases

    if args.machine_out:
        with open(args.machine_out, "w") as f:
            json.dump(machine_info(), f, indent=2)
        print("wrote", args.machine_out)
        return 0

    with open(args.cases) as f:
        spec = json.load(f)
    # "reference" cases (converged references, hours of Cycles) run only when named with --case.
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    from cases_select import full_run_cases
    active = full_run_cases(spec)

    if args.list:
        for c in active:
            print("CASE", c["name"])
        return 0

    names = args.case or [c["name"] for c in active]
    by_name = {c["name"]: c for c in spec["cases"]}
    argv_threads = blender_argv_threads()
    threads = args.threads if args.threads is not None else argv_threads
    if args.threads is not None and argv_threads != args.threads:
        print("WARNING: --threads %s but blender was started with -t %s" % (args.threads, argv_threads), file=sys.stderr)
    repeat = args.repeat if args.repeat is not None else spec["defaults"]["repeat"]
    warmup = args.warmup if args.warmup is not None else spec["defaults"]["warmup"]

    startup = None
    if args.startup_ms:
        samples = [float(x) for x in args.startup_ms.split(",") if x.strip()]
        if samples:
            startup = {"samples_ms": samples, "min_ms": min(samples), "median_ms": statistics.median(samples)}

    header = {
        "schema": SCHEMA,
        "tool": "blender",
        "tool_version": bpy.app.version_string,
        "node": socket.gethostname().split(".")[0],  # short hostname, same as `hostname -s`
        "threads": threads,
        "blender_argv_threads": argv_threads,
        "render_threads": bpy.context.scene.render.threads,
        "cases_sha256": sha256_file(args.cases),
        "timestamp": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
        "startup_ms": startup,
    }

    rc = 0
    done = []
    for name in names:
        case = by_name.get(name)
        if case is None:
            print("unknown case %r" % name, file=sys.stderr)
            return 2
        if case.get("status") == "planned":
            print("SKIP %s (planned)" % name)
            continue
        bpy.ops.wm.read_factory_settings(use_empty=True)
        CURRENT_CASE = name
        if args.mem_pass:
            try:
                if args.mem_setup:
                    case = dict(case, _mem_setup=json.loads(args.mem_setup))
                m = mem_child(case, args.impl)
            except Exception as e:
                m = {"status": "error", "error": repr(e)}
            print("MEM " + json.dumps(m))
            continue
        # A case may set its own warmup/repeat (long cloth cases); the
        # command line still wins.
        c_repeat = args.repeat if args.repeat is not None else case.get("repeat", repeat)
        c_warmup = args.warmup if args.warmup is not None else case.get("warmup", warmup)
        try:
            # Optional per-case caps (expensive rows such as converged bake references).
            res = run_case(case, threads, min(c_repeat, case.get("max_repeat", c_repeat)),
                           min(c_warmup, case.get("max_warmup", c_warmup)), args.impl, args.mesh_out)
        except Exception as e:
            import traceback
            traceback.print_exc()
            res = {"name": name, "op": case["op"], "status": "error", "error": repr(e), "threads": threads}
            rc = 1
        if res["status"] == "ok":
            print("RESULT %-26s min %10.3f ms  median %10.3f ms  mean %10.3f ms  out %s%s" % (
                name, res["min_ms"], res["median_ms"], res["mean_ms"], res["output_counts"],
                "" if res.get("expect_match", True) else "  (DIFFERS FROM cases.json expect)"))
        if args.out:
            merge_out(args.out, header, res)
        done.append(res)
    # Peak memory: untimed, after every case is timed (as meshforge-bench), one
    # fresh Blender process per case, so no timed case follows a memory child.
    if os.environ.get("MESHFORGE_BENCH_MEM", "1") != "0":
        for res in done:
            if res["status"] != "ok":
                continue
            res["mem"] = spawn_mem_child(args, res["name"], argv_threads)
            print("MEMORY %s %s" % (res["name"], json.dumps(res["mem"])))
            if args.out:
                merge_out(args.out, header, res)
    return rc


if __name__ == "__main__":
    code = main()
    sys.stdout.flush()
    # Blender keeps running after --python unless told to quit; exit with our code.
    os._exit(code)
