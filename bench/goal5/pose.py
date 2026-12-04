#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Pose a skinned GLB and write a static copy (harness stand-in until meshforge can pose).

usage: pose.py IN.glb POSE.json OUT.glb
POSE.json: {"<joint name>": [rx, ry, rz], ...}: degrees, applied as a local rotation (X, then Y,
then Z) at the joint, on top of its bind transform; children follow. Joints not named stay in bind
pose. Skinned primitives get linear-blend-skinned POSITIONs; their NORMAL, JOINTS_0 and WEIGHTS_0
are dropped and the skin is removed, so any viewer shows the pose. Materials and unskinned nodes
are kept as they are.
"""
import json, math, struct, sys, pathlib

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from glb import parse_glb, _accessor, _norm_weights, _node_matrix, _mat_mul, _apply, _IDENT  # noqa: E402


def rot_xyz(deg):
    rx, ry, rz = (math.radians(d) for d in deg)
    cx, sx, cy, sy, cz, sz = math.cos(rx), math.sin(rx), math.cos(ry), math.sin(ry), math.cos(rz), math.sin(rz)
    X = [1, 0, 0, 0, 0, cx, sx, 0, 0, -sx, cx, 0, 0, 0, 0, 1]
    Y = [cy, 0, -sy, 0, 0, 1, 0, 0, sy, 0, cy, 0, 0, 0, 0, 1]
    Z = [cz, sz, 0, 0, -sz, cz, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]
    return _mat_mul(Z, _mat_mul(Y, X))


def main():
    src, posef, out = sys.argv[1:4]
    pose = json.loads(pathlib.Path(posef).read_text())
    js, binchunk = parse_glb(pathlib.Path(src).read_bytes())
    nodes = js["nodes"]
    names = {n.get("name"): i for i, n in enumerate(nodes)}
    unknown = [j for j in pose if j not in names]
    if unknown:
        sys.exit(f"pose.py: unknown joints {unknown}; joints in the file: {sorted(k for k in names if k)}")
    parent = {c: i for i, n in enumerate(nodes) for c in n.get("children", [])}
    world = {}

    def w(i):
        if i not in world:
            m = _node_matrix(nodes[i])
            if nodes[i].get("name") in pose:
                m = _mat_mul(m, rot_xyz(pose[nodes[i]["name"]]))
            world[i] = _mat_mul(w(parent[i]), m) if i in parent else m
        return world[i]

    binbuf = bytearray(binchunk)
    binbuf += b"\0" * ((4 - len(binbuf) % 4) % 4)
    posed_prims = 0
    for ni, node in enumerate(nodes):
        if "mesh" not in node or "skin" not in node:
            continue
        skin = js["skins"][node["skin"]]
        ibm = _accessor(js, binchunk, skin["inverseBindMatrices"]) if "inverseBindMatrices" in skin else [_IDENT] * len(skin["joints"])
        jm = [_mat_mul(w(j), list(ibm[k])) for k, j in enumerate(skin["joints"])]
        for prim in js["meshes"][node["mesh"]]["primitives"]:
            a = prim["attributes"]
            if "JOINTS_0" not in a:
                continue
            pos = _accessor(js, binchunk, a["POSITION"])
            jj = _accessor(js, binchunk, a["JOINTS_0"])
            ww = _norm_weights(js, a["WEIGHTS_0"], _accessor(js, binchunk, a["WEIGHTS_0"]))
            new = []
            for p, js4, ws4 in zip(pos, jj, ww):
                acc = [0.0, 0.0, 0.0]
                tot = sum(ws4) or 1.0
                for j, wt in zip(js4, ws4):
                    if wt:
                        q = _apply(jm[j], p)
                        for k in range(3):
                            acc[k] += q[k] * wt / tot
                new.append(acc)
            off = len(binbuf)
            for p in new:
                binbuf += struct.pack("<3f", *p)
            js["bufferViews"].append({"buffer": 0, "byteOffset": off, "byteLength": len(new) * 12})
            js["accessors"].append({"bufferView": len(js["bufferViews"]) - 1, "componentType": 5126, "count": len(new), "type": "VEC3",
                                    "min": [min(p[k] for p in new) for k in range(3)], "max": [max(p[k] for p in new) for k in range(3)]})
            a["POSITION"] = len(js["accessors"]) - 1
            for k in ("NORMAL", "JOINTS_0", "WEIGHTS_0", "TANGENT"):
                a.pop(k, None)
            posed_prims += 1
        del node["skin"]
        node.pop("matrix", None)
        for k in ("translation", "rotation", "scale"):
            node.pop(k, None)  # skinned positions are already in world space
    js.pop("skins", None)
    js["buffers"] = [{"byteLength": len(binbuf)}]
    jb = json.dumps(js).encode()
    jb += b" " * ((4 - len(jb) % 4) % 4)
    total = 12 + 8 + len(jb) + 8 + len(binbuf)
    with open(out, "wb") as f:
        f.write(struct.pack("<4sII", b"glTF", 2, total))
        f.write(struct.pack("<II", len(jb), 0x4E4F534A) + jb)
        f.write(struct.pack("<II", len(binbuf), 0x004E4942) + bytes(binbuf))
    print(json.dumps({"posed_primitives": posed_prims, "joints_posed": sorted(pose), "out": out}))


if __name__ == "__main__":
    main()
