# SPDX-License-Identifier: MIT OR Apache-2.0
"""Minimal GLB (glTF 2.0 binary) reader and writer, standard library only.

The reader flattens every triangle primitive of every mesh instance in the
default scene into world space (node TRS / matrix hierarchy applied). The
primitives of one mesh node (exporters write one per material) are merged into
one entry, and separate nodes stay separate, so the scorer welds each object as
one surface without fusing two objects that merely touch.
"""
from __future__ import annotations

import json
import math
import struct

_COMPONENT = {5120: ("b", 1), 5121: ("B", 1), 5122: ("h", 2), 5123: ("H", 2), 5125: ("I", 4), 5126: ("f", 4)}
_NCOMP = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4, "MAT4": 16}


class GlbError(Exception):
    pass


def _mat_mul(a, b):
    # 4x4 column-major (glTF) multiply: returns a*b
    out = [0.0] * 16
    for c in range(4):
        for r in range(4):
            out[c * 4 + r] = sum(a[k * 4 + r] * b[c * 4 + k] for k in range(4))
    return out


_IDENT = [1.0, 0, 0, 0, 0, 1.0, 0, 0, 0, 0, 1.0, 0, 0, 0, 0, 1.0]


def _node_matrix(node):
    if "matrix" in node:
        return [float(v) for v in node["matrix"]]
    t = node.get("translation", [0, 0, 0])
    x, y, z, w = node.get("rotation", [0, 0, 0, 1])
    s = node.get("scale", [1, 1, 1])
    r = [
        1 - 2 * (y * y + z * z), 2 * (x * y + z * w), 2 * (x * z - y * w), 0,
        2 * (x * y - z * w), 1 - 2 * (x * x + z * z), 2 * (y * z + x * w), 0,
        2 * (x * z + y * w), 2 * (y * z - x * w), 1 - 2 * (x * x + y * y), 0,
        0, 0, 0, 1,
    ]
    for c in range(3):
        for k in range(3):
            r[c * 4 + k] *= s[c]
    r[12], r[13], r[14] = t
    return r


def _apply(m, p):
    x, y, z = p
    return (
        m[0] * x + m[4] * y + m[8] * z + m[12],
        m[1] * x + m[5] * y + m[9] * z + m[13],
        m[2] * x + m[6] * y + m[10] * z + m[14],
    )


def _det3(m):
    return (m[0] * (m[5] * m[10] - m[9] * m[6]) - m[4] * (m[1] * m[10] - m[9] * m[2]) + m[8] * (m[1] * m[6] - m[5] * m[2]))


def parse_glb(data: bytes):
    if len(data) < 20 or data[:4] != b"glTF":
        raise GlbError("not a GLB file")
    _, version, length = struct.unpack_from("<4sII", data, 0)
    if version != 2:
        raise GlbError(f"GLB version {version} unsupported")
    off, js, binchunk = 12, None, b""
    while off + 8 <= min(length, len(data)):
        clen, ctype = struct.unpack_from("<II", data, off)
        chunk = data[off + 8: off + 8 + clen]
        if ctype == 0x4E4F534A:
            js = json.loads(chunk.decode("utf-8"))
        elif ctype == 0x004E4942:
            binchunk = chunk
        off += 8 + clen
    if js is None:
        raise GlbError("GLB has no JSON chunk")
    return js, binchunk


def _accessor(js, binchunk, idx):
    acc = js["accessors"][idx]
    if "sparse" in acc:
        raise GlbError("sparse accessors unsupported")
    fmt, size = _COMPONENT[acc["componentType"]]
    n = _NCOMP[acc["type"]]
    count = acc["count"]
    bv = js["bufferViews"][acc["bufferView"]]
    if bv.get("buffer", 0) != 0:
        raise GlbError("external buffers unsupported")
    base = bv.get("byteOffset", 0) + acc.get("byteOffset", 0)
    stride = bv.get("byteStride") or size * n
    out = []
    st = struct.Struct("<" + fmt * n)
    for i in range(count):
        v = st.unpack_from(binchunk, base + i * stride)
        out.append(v if n > 1 else v[0])
    return out


def _norm_weights(js, acc_idx, vals):
    """WEIGHTS_0 may be normalized unsigned byte/short: scale to 0..1."""
    acc = js["accessors"][acc_idx]
    if acc["componentType"] == 5126:
        return vals
    scale = 255.0 if acc["componentType"] == 5121 else 65535.0
    return [tuple(x / scale for x in v) for v in vals]


def load_glb(path_or_bytes):
    """Returns one entry per mesh node instance (its primitives merged): {"name", "positions", "triangles"},
    world space."""
    data = path_or_bytes if isinstance(path_or_bytes, (bytes, bytearray)) else open(path_or_bytes, "rb").read()
    js, binchunk = parse_glb(bytes(data))
    for ext in js.get("extensionsRequired", []):
        raise GlbError(f"required extension {ext} unsupported")
    nodes = js.get("nodes", [])
    scenes = js.get("scenes", [])
    if scenes:
        roots = scenes[js.get("scene", 0)].get("nodes", [])
    else:
        children = {c for n in nodes for c in n.get("children", [])}
        roots = [i for i in range(len(nodes)) if i not in children]
    prims = []

    def visit(i, parent, depth):
        if depth > 64:
            raise GlbError("node hierarchy too deep")
        node = nodes[i]
        m = _mat_mul(parent, _node_matrix(node))
        if "mesh" in node:
            mesh = js["meshes"][node["mesh"]]
            flip = _det3(m) < 0
            # One entry per mesh node: all its primitives (one per material) are merged, so a
            # multi-material object is welded as one surface. Separate nodes stay separate.
            pos, tris, jw = [], [], []
            skin = js["skins"][node["skin"]] if "skin" in node and js.get("skins") else None
            for prim in mesh.get("primitives", []):
                mode = prim.get("mode", 4)
                if mode != 4 or "POSITION" not in prim["attributes"]:
                    continue
                base = len(pos)
                p = [_apply(m, q) for q in _accessor(js, binchunk, prim["attributes"]["POSITION"])]
                if skin is not None:
                    a = prim["attributes"]
                    if "JOINTS_0" in a and "WEIGHTS_0" in a:
                        jw += list(zip(_accessor(js, binchunk, a["JOINTS_0"]), _norm_weights(js, a["WEIGHTS_0"], _accessor(js, binchunk, a["WEIGHTS_0"]))))
                    else:
                        jw += [None] * len(p)
                idx = _accessor(js, binchunk, prim["indices"]) if "indices" in prim else list(range(len(p)))
                pos += p
                for t in range(0, len(idx) - 2, 3):
                    a, b, c = idx[t] + base, idx[t + 1] + base, idx[t + 2] + base
                    tris.append((a, c, b) if flip else (a, b, c))
            if tris:
                ent = {"name": f"{node.get('name', mesh.get('name', 'mesh'))}#{i}", "node": node.get("name", mesh.get("name", "mesh")),
                       "positions": pos, "triangles": tris}
                if skin is not None:
                    ent["skin"] = {"joints": [nodes[j].get("name", f"joint{j}") for j in skin["joints"]], "jw": jw}
                prims.append(ent)
        for c in node.get("children", []):
            visit(c, m, depth + 1)

    for r in roots:
        visit(r, _IDENT, 0)
    return prims


def write_glb(path, meshes):
    """Writes a GLB with one node per mesh. meshes: [(name, positions, triangles, translation|None)]."""
    write_glb_multi(path, [(name, [(pos, tris)], tr) for name, pos, tris, tr in meshes])


def write_glb_multi(path, meshes):
    """One node per mesh, several primitives per mesh (each with its own vertices, as exporters
    write one primitive per material). meshes: [(name, [(positions, triangles), ...], translation|None)]."""
    binbuf = bytearray()
    js = {"asset": {"version": "2.0", "generator": "agentbench test writer"}, "scenes": [{"nodes": []}], "scene": 0,
          "nodes": [], "meshes": [], "accessors": [], "bufferViews": []}
    for name, parts, tr in meshes:
        prims = []
        for pos, tris in parts:
            po = len(binbuf)
            for p in pos:
                binbuf += struct.pack("<3f", *p)
            io = len(binbuf)
            for t in tris:
                binbuf += struct.pack("<3I", *t)
            mins = [min(p[k] for p in pos) for k in range(3)]
            maxs = [max(p[k] for p in pos) for k in range(3)]
            bv0 = len(js["bufferViews"])
            js["bufferViews"] += [{"buffer": 0, "byteOffset": po, "byteLength": io - po},
                                  {"buffer": 0, "byteOffset": io, "byteLength": len(binbuf) - io}]
            a0 = len(js["accessors"])
            js["accessors"] += [{"bufferView": bv0, "componentType": 5126, "count": len(pos), "type": "VEC3", "min": mins, "max": maxs},
                                {"bufferView": bv0 + 1, "componentType": 5125, "count": len(tris) * 3, "type": "SCALAR"}]
            prims.append({"attributes": {"POSITION": a0}, "indices": a0 + 1})
        js["meshes"].append({"name": name, "primitives": prims})
        node = {"name": name, "mesh": len(js["meshes"]) - 1}
        if tr:
            node["translation"] = list(tr)
        js["scenes"][0]["nodes"].append(len(js["nodes"]))
        js["nodes"].append(node)
    js["buffers"] = [{"byteLength": len(binbuf)}]
    jb = json.dumps(js).encode()
    jb += b" " * ((4 - len(jb) % 4) % 4)
    binbuf += b"\0" * ((4 - len(binbuf) % 4) % 4)
    total = 12 + 8 + len(jb) + 8 + len(binbuf)
    with open(path, "wb") as f:
        f.write(struct.pack("<4sII", b"glTF", 2, total))
        f.write(struct.pack("<II", len(jb), 0x4E4F534A) + jb)
        f.write(struct.pack("<II", len(binbuf), 0x004E4942) + bytes(binbuf))


# Test helpers: closed, outward-wound primitive meshes.
def box(cx, cy, cz, sx, sy, sz):
    hx, hy, hz = sx / 2, sy / 2, sz / 2
    p = [(cx + x * hx, cy + y * hy, cz + z * hz) for x in (-1, 1) for y in (-1, 1) for z in (-1, 1)]
    # index = (x>0)*4 + (y>0)*2 + (z>0)
    quads = [(0, 1, 3, 2), (4, 6, 7, 5), (0, 4, 5, 1), (2, 3, 7, 6), (0, 2, 6, 4), (1, 5, 7, 3)]
    tris = []
    for a, b, c, d in quads:
        tris += [(a, b, c), (a, c, d)]
    return p, tris


def cylinder(cx, cy0, cz, r, h, seg, phase=0.0):
    p = []
    for k in range(seg):
        a = phase + 2 * math.pi * k / seg
        p.append((cx + r * math.cos(a), cy0, cz + r * math.sin(a)))
    for k in range(seg):
        a = phase + 2 * math.pi * k / seg
        p.append((cx + r * math.cos(a), cy0 + h, cz + r * math.sin(a)))
    p += [(cx, cy0, cz), (cx, cy0 + h, cz)]
    b, t = 2 * seg, 2 * seg + 1
    tris = []
    for k in range(seg):
        k1 = (k + 1) % seg
        tris += [(k, seg + k1, k1), (k, seg + k, seg + k1)]
        tris.append((b, k, k1))
        tris.append((t, seg + k1, seg + k))
    return p, tris


def write_scene(path, nodes, skin=None):
    """Writes a GLB of named mesh nodes, optionally skinned to one skeleton.

    nodes: [{"name", "mesh": (positions, triangles), "translation": None | [x, y, z],
             "weights": None | [((j0, j1, j2, j3), (w0, w1, w2, w3)) per vertex]}]
    skin:  None | {"joints": [(name, [x, y, z] relative to parent, parent index | None)]}
           (rest pose translations only; inverse bind matrices are the inverse world translations).
    Every node with "weights" is skinned to the skin.
    """
    binbuf = bytearray()
    js = {"asset": {"version": "2.0", "generator": "agentbench start-file writer"}, "scenes": [{"nodes": []}], "scene": 0,
          "nodes": [], "meshes": [], "accessors": [], "bufferViews": []}

    def view(data, target=None):
        while len(binbuf) % 4:
            binbuf.append(0)
        o = len(binbuf)
        binbuf.extend(data)
        bv = {"buffer": 0, "byteOffset": o, "byteLength": len(data)}
        if target:
            bv["target"] = target
        js["bufferViews"].append(bv)
        return len(js["bufferViews"]) - 1

    def accessor(bv, ctype, count, typ, **kw):
        js["accessors"].append(dict(bufferView=bv, componentType=ctype, count=count, type=typ, **kw))
        return len(js["accessors"]) - 1

    skin_index = None
    if skin:
        joints = skin["joints"]
        world = []
        for name, tr, parent in joints:
            w = list(tr) if parent is None else [world[parent][k] + tr[k] for k in range(3)]
            world.append(w)
        first = len(js["nodes"])
        for k, (name, tr, parent) in enumerate(joints):
            js["nodes"].append({"name": name, "translation": list(tr)})
        for k, (name, tr, parent) in enumerate(joints):
            if parent is None:
                js["scenes"][0]["nodes"].append(first + k)
            else:
                js["nodes"][first + parent].setdefault("children", []).append(first + k)
        ibm = bytearray()
        for w in world:
            ibm += struct.pack("<16f", 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, -w[0], -w[1], -w[2], 1)
        a = accessor(view(bytes(ibm)), 5126, len(world), "MAT4")
        js["skins"] = [{"joints": [first + k for k in range(len(joints))], "inverseBindMatrices": a,
                        "skeleton": first + next(k for k, j in enumerate(joints) if j[2] is None)}]
        skin_index = 0
    for nd in nodes:
        pos, tris = nd["mesh"]
        pb = b"".join(struct.pack("<3f", *p) for p in pos)
        mins = [min(p[k] for p in pos) for k in range(3)]
        maxs = [max(p[k] for p in pos) for k in range(3)]
        attrs = {"POSITION": accessor(view(pb, 34962), 5126, len(pos), "VEC3", min=mins, max=maxs)}
        if nd.get("weights"):
            jb = b"".join(struct.pack("<4H", *j) for j, w in nd["weights"])
            wb = b"".join(struct.pack("<4f", *w) for j, w in nd["weights"])
            attrs["JOINTS_0"] = accessor(view(jb, 34962), 5123, len(pos), "VEC4")
            attrs["WEIGHTS_0"] = accessor(view(wb, 34962), 5126, len(pos), "VEC4")
        ib = b"".join(struct.pack("<3I", *t) for t in tris)
        ia = accessor(view(ib, 34963), 5125, len(tris) * 3, "SCALAR")
        js["meshes"].append({"name": nd["name"], "primitives": [{"attributes": attrs, "indices": ia}]})
        node = {"name": nd["name"], "mesh": len(js["meshes"]) - 1}
        if nd.get("translation"):
            node["translation"] = list(nd["translation"])
        if nd.get("weights") and skin_index is not None:
            node["skin"] = skin_index
        js["scenes"][0]["nodes"].append(len(js["nodes"]))
        js["nodes"].append(node)
    while len(binbuf) % 4:
        binbuf.append(0)
    js["buffers"] = [{"byteLength": len(binbuf)}]
    jb = json.dumps(js, separators=(",", ":")).encode()
    jb += b" " * ((4 - len(jb) % 4) % 4)
    total = 12 + 8 + len(jb) + 8 + len(binbuf)
    with open(path, "wb") as f:
        f.write(struct.pack("<4sII", b"glTF", 2, total))
        f.write(struct.pack("<II", len(jb), 0x4E4F534A) + jb)
        f.write(struct.pack("<II", len(binbuf), 0x004E4942) + bytes(binbuf))
