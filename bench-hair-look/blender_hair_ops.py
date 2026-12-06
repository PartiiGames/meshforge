# Blender side of the hair score's geometry comparison: loads a curve file
# (MFH1 from `meshforge hair-look`, or MFHC), runs Blender's bundled hair
# node groups (Essentials asset file, used as black boxes through their
# public sockets) for the given steps, evaluates, and writes the result as
# MFHC plus timing JSON.
#
#   blender -b --factory-startup --python bench-hair-look/blender_hair_ops.py -- \
#       <input> <steps.json> <out.mfhc> [--threads N]
import bpy, json, os, struct, sys, time
import numpy as np

argv = sys.argv[sys.argv.index("--") + 1:]
inp, steps_path, outp = argv[0], argv[1], argv[2]
steps = json.load(open(steps_path))
steps = steps.get("steps", steps) if isinstance(steps, dict) else steps
if "--threads" in argv:
    bpy.context.scene.render.threads_mode = "FIXED"
    bpy.context.scene.render.threads = int(argv[argv.index("--threads") + 1])

raw = open(inp, "rb").read()
if raw[:4] == b"MFH1":
    nc, npnt = struct.unpack_from("<II", raw, 4); o = 12
elif raw[:4] == b"MFHC":
    _, nc, npnt = struct.unpack_from("<III", raw, 4); o = 16
else:
    raise SystemExit("not a curve file: " + inp)
off = np.frombuffer(raw, "<u4", nc + 1, o); o += 4 * (nc + 1)
pos = np.frombuffer(raw, "<f4", npnt * 3, o)

ASSETS = "datafiles/assets/nodes/procedural_hair_node_assets.blend"
def group(name):
    if name not in bpy.data.node_groups:
        ver = "%d.%d" % bpy.app.version[:2]
        path = os.path.join(os.path.dirname(bpy.app.binary_path), ver, ASSETS)
        with bpy.data.libraries.load(path) as (src, dst):
            dst.node_groups = [name]
    return bpy.data.node_groups[name]

def sock(node, name):
    for s in node.inputs:
        if s.name == name:
            return s
    raise KeyError(name)

# Input curves (positions as given; Blender's axes do not matter here).
hc = bpy.data.hair_curves.new("input")
hc.add_curves(np.diff(off).astype(int).tolist())
hc.position_data.foreach_set("vector", pos)
# Guide maps from meshforge's hair-ops (<out>.guides.json next to the
# meshforge result, passed as --guides): the Clump / Curl groups' Guide Index
# input then uses the same guides on both sides.
gmaps = []
if "--guides" in argv and os.path.exists(argv[argv.index("--guides") + 1]):
    gmaps = json.load(open(argv[argv.index("--guides") + 1]))
    for k, gm in enumerate(gmaps):
        a = hc.attributes.new("mf_guide_%d" % k, "INT", "CURVE")
        a.data.foreach_set("value", gm)
src = bpy.data.objects.new("input", hc)
bpy.context.scene.collection.objects.link(src)

tree = bpy.data.node_groups.new("ops", "GeometryNodeTree")
tree.interface.new_socket("Geometry", in_out="INPUT", socket_type="NodeSocketGeometry")
tree.interface.new_socket("Geometry", in_out="OUTPUT", socket_type="NodeSocketGeometry")
tree.nodes.new("NodeGroupInput")
gout = tree.nodes.new("NodeGroupOutput")
info = tree.nodes.new("GeometryNodeObjectInfo")
info.inputs["Object"].default_value = src
cur = info.outputs["Geometry"]
for st in steps:
    op = st["op"]
    g = tree.nodes.new("GeometryNodeGroup")
    if op == "trim":
        g.node_tree = group("Trim Hair Curves")
        sock(g, "Replace Length").default_value = True
        sock(g, "Length").default_value = float(st["length"])
    elif op == "smooth":
        g.node_tree = group("Smooth Hair Curves")
        sock(g, "Amount").default_value = float(st.get("amount", 1.0))
        sock(g, "Iterations").default_value = int(st.get("iterations", 10))
        sock(g, "Weight").default_value = float(st.get("weight", 0.5))
        sock(g, "Preserve Length").default_value = True
    elif op == "straighten":
        g.node_tree = group("Straighten Hair Curves")
        sock(g, "Amount").default_value = float(st.get("amount", 1.0))
        sock(g, "Preserve Length").default_value = True
    elif op == "frizz":
        g.node_tree = group("Frizz Hair Curves")
        sock(g, "Distance").default_value = float(st.get("distance", 0.01))
        sock(g, "Shape").default_value = 0.5
        sock(g, "Cumulative Offset").default_value = True
        sock(g, "Seed").default_value = int(st.get("seed", 7))
    elif op == "curl":
        g.node_tree = group("Curl Hair Curves")
        sock(g, "Radius").default_value = float(st.get("radius", 0.01))
        sock(g, "Frequency").default_value = float(st.get("frequency", 10.0))
        sock(g, "Curl Start").default_value = float(st.get("start", 0.1))
        sock(g, "Seed").default_value = int(st.get("seed", 7))
    elif op == "clump":
        g.node_tree = group("Clump Hair Curves")
        sock(g, "Existing Guide Map").default_value = False
        sock(g, "Guide Distance").default_value = float(st.get("guide_distance", 0.02))
        sock(g, "Factor").default_value = float(st.get("factor", 1.0))
        sock(g, "Shape").default_value = 0.5
        sock(g, "Seed").default_value = int(st.get("seed", 7))
    else:
        raise SystemExit("unknown step " + op)
    if op in ("clump", "curl") and gmaps:
        k = sum(1 for x in steps[: steps.index(st)] if x["op"] in ("clump", "curl"))
        na = tree.nodes.new("GeometryNodeInputNamedAttribute")
        na.data_type = "INT"
        na.inputs["Name"].default_value = "mf_guide_%d" % k
        tree.links.new(na.outputs["Attribute"], sock(g, "Guide Index"))
    tree.links.new(cur, sock(g, "Geometry"))
    cur = g.outputs["Geometry"]
tree.links.new(cur, gout.inputs[0])
ob = bpy.data.objects.new("out", bpy.data.hair_curves.new("out"))
bpy.context.scene.collection.objects.link(ob)
mod = ob.modifiers.new("ops", "NODES")
mod.node_group = tree

times = []
for rep in range(3):
    ob.update_tag()
    t = time.perf_counter()
    dg = bpy.context.evaluated_depsgraph_get()
    cv = ob.evaluated_get(dg).data
    p = np.empty(len(cv.points) * 3, dtype=np.float32)
    cv.attributes["position"].data.foreach_get("vector", p)
    times.append(time.perf_counter() - t)
o2 = np.empty(len(cv.curves) + 1, dtype=np.int32)
cv.curve_offset_data.foreach_get("value", o2)
with open(outp, "wb") as f:
    f.write(b"MFHC" + struct.pack("<III", 1, len(o2) - 1, len(p) // 3))
    f.write(o2.astype("<u4").tobytes())
    f.write(p.astype("<f4").tobytes())
r = {"strands": int(len(o2) - 1), "points": int(len(p) // 3), "ms_first": round(times[0] * 1e3, 2),
     "ms_warm_min": round(min(times[1:]) * 1e3, 2), "blender": bpy.app.version_string}
json.dump(r, open(outp + ".json", "w"))
print("HAIROPS", json.dumps(r))
