"""Untimed scene preparation for the scene bake rows (bench-blender/scenes.json).

Run inside headless Blender after fetch_scene.py has extracted the scene:

    blender -b --factory-startup <scene>.blend --python scene_export.py -- \
        --scene _mainScene --out <dir>/<name>.obj [--uv-size 2048]

Writes one OBJ for both benchmark sides: every render-visible mesh instance
of the scene (modifiers and instancing evaluated, world space) joined into
one mesh, polygons whose material is glass left out (the bakes are opaque,
so lamp covers and window panes would block every light), and one lightmap
UV layer (`vt`) from Smart UV Project, repacked, made once here so both sides
bake the same chart layout. Positions and UVs are written as float32 values
(%.9g). Nothing is timed; the OBJ is never committed. Prints
`SCENE_EXPORT <path> tris=<n> sha256=<hex>`.
"""
import argparse
import hashlib
import math
import sys

import bpy
import numpy as np


def glass(mat):
    return mat is not None and "glass" in mat.name.lower()


def main():
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    ap = argparse.ArgumentParser()
    ap.add_argument("--scene", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--margin", type=float, default=0.001)
    a = ap.parse_args(argv)

    sc = bpy.data.scenes[a.scene]
    dg = sc.view_layers[0].depsgraph
    dg.update()
    P, S, C = [], [], []
    vbase = 0
    dropped = 0
    for inst in dg.object_instances:
        ob = inst.object
        if ob.type != "MESH" or not inst.show_self:
            continue
        me = ob.data
        nv, nl, nf = len(me.vertices), len(me.loops), len(me.polygons)
        if nf == 0:
            continue
        co = np.empty(nv * 3, dtype=np.float32)
        me.vertices.foreach_get("co", co)
        co = co.reshape(-1, 3).astype(np.float64)
        m = np.array(inst.matrix_world, dtype=np.float64)
        co = co @ m[:3, :3].T + m[:3, 3]
        vi = np.empty(nl, dtype=np.int64)
        me.loops.foreach_get("vertex_index", vi)
        tot = np.empty(nf, dtype=np.int64)
        me.polygons.foreach_get("loop_total", tot)
        mi = np.empty(nf, dtype=np.int64)
        me.polygons.foreach_get("material_index", mi)
        mats = [s.material for s in ob.material_slots] or [None]
        bad = np.array([glass(mats[i]) if i < len(mats) else False for i in range(max(len(mats), 1))])
        keep = ~bad[np.minimum(mi, len(bad) - 1)]
        # Mirrored instances flip the winding; keep normals outward.
        if np.linalg.det(m[:3, :3]) < 0:
            starts = np.concatenate([[0], np.cumsum(tot)[:-1]])
            vi = np.concatenate([vi[s:s + t][::-1] for s, t in zip(starts, tot)])
        lk = np.repeat(keep, tot)
        dropped += int((~keep).sum())
        P.append(co)
        S.append(tot[keep])
        C.append(vi[lk] + vbase)
        vbase += nv
    pos = np.concatenate(P)
    sizes = np.concatenate(S)
    corners = np.concatenate(C)
    # Drop unused vertices.
    used = np.zeros(len(pos), dtype=bool)
    used[corners] = True
    remap = np.cumsum(used) - 1
    pos = pos[used].astype(np.float32)
    corners = remap[corners]

    me = bpy.data.meshes.new("scene")
    me.vertices.add(len(pos))
    me.vertices.foreach_set("co", pos.ravel())
    me.loops.add(len(corners))
    me.loops.foreach_set("vertex_index", corners.astype(np.int32))
    me.polygons.add(len(sizes))
    me.polygons.foreach_set("loop_start", np.concatenate([[0], np.cumsum(sizes)[:-1]]).astype(np.int32))
    me.polygons.foreach_set("loop_total", sizes.astype(np.int32))
    me.update(calc_edges=True)
    ob = bpy.data.objects.new("scene", me)
    nsc = bpy.data.scenes.new("export")
    nsc.collection.objects.link(ob)
    # Headless runs usually have no window; with one, show the export scene.
    windows = bpy.context.window_manager.windows
    if len(windows) > 0:
        windows[0].scene = nsc
    with bpy.context.temp_override(scene=nsc, view_layer=nsc.view_layers[0], active_object=ob,
                                   object=ob, selected_objects=[ob], selected_editable_objects=[ob]):
        ob.select_set(True)
        nsc.view_layers[0].objects.active = ob
        bpy.ops.object.mode_set(mode="EDIT")
        bpy.ops.mesh.select_all(action="SELECT")
        bpy.ops.uv.smart_project(angle_limit=math.radians(66.0), island_margin=a.margin,
                                 area_weight=0.0, correct_aspect=True, scale_to_bounds=False)
        # Smart UV Project's own layout covers under 10 % of the square on
        # this many islands; repack (bounding boxes, rotation): about 39 %.
        bpy.ops.uv.select_all(action="SELECT")
        bpy.ops.uv.pack_islands(udim_source="CLOSEST_UDIM", rotate=True, margin_method="FRACTION",
                                margin=a.margin, shape_method="AABB")
        bpy.ops.object.mode_set(mode="OBJECT")
    uv = np.empty(len(me.loops) * 2, dtype=np.float32)
    me.uv_layers.active.data.foreach_get("uv", uv)
    uv = uv.reshape(-1, 2)
    # One vt per distinct (u, v) pair.
    uvu, uvi = np.unique(uv.view(np.uint64).ravel(), return_inverse=True)
    uvu = uvu.view(np.float32).reshape(-1, 2)

    out = []
    out.append("# meshforge bench scene: %s (scene %s), %d polygons, glass polygons dropped: %d\n"
               % (bpy.path.basename(bpy.data.filepath), a.scene, len(sizes), dropped))
    out.append("".join("v %.9g %.9g %.9g\n" % tuple(p) for p in pos.tolist()))
    out.append("".join("vt %.9g %.9g\n" % tuple(t) for t in uvu.tolist()))
    lines = []
    c = 0
    v1 = (corners + 1).tolist()
    t1 = (uvi.ravel() + 1).tolist()
    for s in sizes.tolist():
        lines.append("f " + " ".join("%d/%d" % (v1[k], t1[k]) for k in range(c, c + s)) + "\n")
        c += s
    out.append("".join(lines))
    data = "".join(out).encode()
    with open(a.out, "wb") as fh:
        fh.write(data)
    tris = int((sizes - 2).sum())
    print("SCENE_EXPORT %s polygons=%d tris=%d dropped_glass=%d sha256=%s"
          % (a.out, len(sizes), tris, dropped, hashlib.sha256(data).hexdigest()))


main()
