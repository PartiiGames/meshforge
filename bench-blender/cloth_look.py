# Blender's equivalent of meshforge's cloth look (ops::cloth::apply_look) on a
# result mesh (.mfbq): Subdivision Surface (Catmull-Clark, `levels`, not the
# limit surface), then Solidify (thickness, offset, rim fill, no even
# thickness), then smooth shading with hard edges above 30 degrees (the
# "Smooth by Angle" modifier that Object > Shade Auto Smooth adds), evaluated
# into a new mesh and its corner normals read. Timed per repeat on a fresh
# object (warm-up first), median reported. The modifiers are added switched
# off (the shading operator evaluates the depsgraph) and switched on inside
# the timed part, so every timed evaluation runs the whole stack.
#   blender -b --factory-startup -t 4 --python cloth_look.py -- \
#     --in raw.mfbq [--out look.mfbq] [--normals-out look.cn] \
#     [--thickness 0.003] [--offset 0] [--levels 1] [--repeat 5]
# Our own script; Blender is driven only through its public Python API.
import argparse, json, math, os, struct, sys, time
import bpy
import numpy as np


def read_mfbq(path):
    data = open(path, "rb").read()
    assert data[:4] == b"MFBQ", path
    _v, nv, nf, nc, _f = struct.unpack("<5I", data[4:24])
    o = 24
    pos = np.frombuffer(data, "<f4", nv * 3, o).reshape(-1, 3); o += nv * 12
    sizes = np.frombuffer(data, "<u4", nf, o); o += nf * 4
    corners = np.frombuffer(data, "<u4", nc, o)
    return pos, sizes, corners


def write_mfbq(path, me):
    nv, nf, nc = len(me.vertices), len(me.polygons), len(me.loops)
    co = np.empty(nv * 3, np.float32); me.vertices.foreach_get("co", co)
    sizes = np.empty(nf, np.int32); me.polygons.foreach_get("loop_total", sizes)
    corners = np.empty(nc, np.int32); me.loops.foreach_get("vertex_index", corners)
    with open(path, "wb") as f:
        f.write(b"MFBQ" + struct.pack("<5I", 1, nv, nf, nc, 0))
        f.write(co.astype("<f4").tobytes()); f.write(sizes.astype("<u4").tobytes())
        f.write(corners.astype("<u4").tobytes())


def build(pos, sizes, corners):
    me = bpy.data.meshes.new("cloth")
    me.vertices.add(len(pos)); me.vertices.foreach_set("co", pos.astype(np.float32).ravel())
    me.loops.add(len(corners)); me.loops.foreach_set("vertex_index", corners.astype(np.int32))
    me.polygons.add(len(sizes))
    st = np.zeros(len(sizes), np.int32); st[1:] = np.cumsum(sizes)[:-1]
    me.polygons.foreach_set("loop_start", st)
    me.update(calc_edges=True)
    ob = bpy.data.objects.new("cloth", me)
    bpy.context.scene.collection.objects.link(ob)
    return ob


def add_look(ob, a):
    if a.levels > 0:
        m = ob.modifiers.new("subsurf", "SUBSURF")
        m.subdivision_type = "CATMULL_CLARK"
        m.levels = m.render_levels = a.levels
        m.use_limit_surface = False
        m.use_creases = False
        m.use_custom_normals = False
    if a.thickness > 0:
        m = ob.modifiers.new("solidify", "SOLIDIFY")
        m.thickness = a.thickness
        m.offset = a.offset
        m.use_rim = True
        m.use_even_offset = False
    bpy.context.view_layer.objects.active = ob
    ob.select_set(True)
    # Shade Auto Smooth: smooth shading + the "Smooth by Angle" modifier last.
    try:
        bpy.ops.object.shade_auto_smooth(use_auto_smooth=True, angle=math.radians(30.0))
        shading = "smooth_by_angle_30"
    except Exception as e:  # noqa: BLE001
        print("WARN shade_auto_smooth failed:", e)
        bpy.ops.object.shade_smooth()
        shading = "smooth"
    # Operators evaluate the depsgraph: switch the stack off here and on
    # inside the timed part, so the timed evaluation runs every modifier.
    for m in ob.modifiers:
        m.show_viewport = False
    bpy.context.evaluated_depsgraph_get().update()
    return shading


def main():
    argv = sys.argv[sys.argv.index("--") + 1:]
    ap = argparse.ArgumentParser()
    ap.add_argument("--in", dest="inp", required=True)
    ap.add_argument("--out")
    ap.add_argument("--normals-out")
    ap.add_argument("--thickness", type=float, default=0.003)
    ap.add_argument("--offset", type=float, default=0.0)
    ap.add_argument("--levels", type=int, default=1)
    ap.add_argument("--repeat", type=int, default=5)
    ap.add_argument("--threads", type=int, help="the -t given to Blender, echoed")
    a = ap.parse_args(argv)
    bpy.ops.wm.read_factory_settings(use_empty=True)
    pos, sizes, corners = read_mfbq(a.inp)
    times, shading, out = [], None, None
    for i in range(a.repeat + 1):  # the first is a warm-up
        ob = build(pos, sizes, corners)
        shading = add_look(ob, a)
        t = time.perf_counter()
        for m in ob.modifiers:
            m.show_viewport = True
        dg = bpy.context.evaluated_depsgraph_get()
        dg.update()
        me = bpy.data.meshes.new_from_object(ob.evaluated_get(dg))
        cn = np.empty(len(me.loops) * 3, np.float32)
        me.corner_normals.foreach_get("vector", cn)
        dt = (time.perf_counter() - t) * 1000.0
        if i > 0:
            times.append(dt)
        if out is not None:
            bpy.data.meshes.remove(out[0])
        out = (me, cn)
        old = ob.data
        bpy.data.objects.remove(ob)
        bpy.data.meshes.remove(old)
    me, cn = out
    if a.out:
        write_mfbq(a.out, me)
    if a.normals_out:
        cn.astype("<f4").tofile(a.normals_out)
    s = sorted(times)
    print("CLOTHLOOK " + json.dumps({
        "in": a.inp, "threads": a.threads,
        "thickness": a.thickness, "offset": a.offset, "levels": a.levels, "shading": shading,
        "faces_in": int(len(sizes)), "faces_out": len(me.polygons), "verts_out": len(me.vertices),
        "median_ms": round(s[len(s) // 2], 3), "times_ms": [round(t, 3) for t in times],
        "blender": bpy.app.version_string}))


if __name__ == "__main__":
    main(); sys.stdout.flush(); os._exit(0)
