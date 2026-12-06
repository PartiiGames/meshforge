# Renders one meshforge hair-look groom in Blender Cycles (headless).
#
#   blender -b --factory-startup --python bench-hair-look/blender_hair.py -- \
#       <groom_dir> [--samples 128] [--threads 4] [--size N] [--no-denoise]
#
# Reads <groom_dir>/scene.json, groom.bin and the OBJ meshes written by
# `meshforge hair-look`; builds a Curves object (per-point radius, per-strand
# absorption as the curve attribute mf_sigma), a Principled Hair BSDF
# (Chiang model, absorption-coefficient parametrisation, so both renderers
# see the same sigma_a), Diffuse BSDF meshes, the same sun lights, world
# colour and cameras; writes <groom_dir>/bl_v<k>.png, the hair coverage
# bl_a<k>.png and bl_run.json.
# Uses only Blender's public Python API (Blender is a black box here).
import bpy, json, math, os, struct, sys, time
import numpy as np
from mathutils import Vector

argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
gdir = argv[0]
def opt(name, default):
    return type(default)(argv[argv.index(name) + 1]) if name in argv else default
samples = opt("--samples", 128)
threads = opt("--threads", 4)
denoise = "--no-denoise" not in argv
sc_json = json.load(open(os.path.join(gdir, "scene.json")))
size = opt("--size", int(sc_json["size"]))

def B(v):  # meshforge (Y up, face +Z) -> Blender (Z up)
    return Vector((v[0], -v[2], v[1]))

t_setup = time.perf_counter()
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.engine = "CYCLES"
sc.cycles.device = "CPU"
sc.cycles.samples = samples
sc.cycles.use_adaptive_sampling = False
sc.cycles.use_denoising = denoise
sc.cycles.seed = 0
sc.render.threads_mode = "FIXED"
sc.render.threads = threads
sc.render.resolution_x = size
sc.render.resolution_y = size
sc.render.resolution_percentage = 100
sc.view_settings.view_transform = "Standard"
sc.view_settings.look = "None"
sc.render.image_settings.file_format = "PNG"
sc.render.image_settings.color_mode = "RGB"
if hasattr(sc, "cycles_curves"):
    sc.cycles_curves.shape = "THICK"

w = bpy.data.worlds.new("world")
w.use_nodes = True
amb = sc_json["ambient"]
w.node_tree.nodes["Background"].inputs[0].default_value = (amb[0], amb[1], amb[2], 1.0)
w.node_tree.nodes["Background"].inputs[1].default_value = 1.0
sc.world = w

def diffuse(name, rgb):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    nt = m.node_tree
    for n in list(nt.nodes):
        if n.type != "OUTPUT_MATERIAL":
            nt.nodes.remove(n)
    d = nt.nodes.new("ShaderNodeBsdfDiffuse")
    d.inputs["Color"].default_value = (rgb[0], rgb[1], rgb[2], 1.0)
    d.inputs["Roughness"].default_value = 0.0
    nt.links.new(d.outputs[0], nt.nodes["Material Output"].inputs["Surface"])
    return m

for i, mesh in enumerate(sc_json["meshes"]):
    bpy.ops.wm.obj_import(filepath=os.path.join(gdir, mesh["obj"]), forward_axis="NEGATIVE_Z", up_axis="Y")
    for o in bpy.context.selected_objects:
        o.data.materials.clear()
        o.data.materials.append(diffuse("m%d" % i, mesh["albedo"]))
        for p in o.data.polygons:
            p.use_smooth = True

# Curves.
raw = open(os.path.join(gdir, "groom.bin"), "rb").read()
assert raw[:4] == b"MFH1", "not a meshforge groom"
nc, npnt = struct.unpack_from("<II", raw, 4)
off = 12
offsets = np.frombuffer(raw, dtype="<u4", count=nc + 1, offset=off); off += 4 * (nc + 1)
pos = np.frombuffer(raw, dtype="<f4", count=npnt * 3, offset=off).reshape(-1, 3); off += 12 * npnt
rad = np.frombuffer(raw, dtype="<f4", count=npnt, offset=off); off += 4 * npnt
sig = np.frombuffer(raw, dtype="<f4", count=nc * 3, offset=off).reshape(-1, 3)
pb = np.empty_like(pos)
pb[:, 0] = pos[:, 0]; pb[:, 1] = -pos[:, 2]; pb[:, 2] = pos[:, 1]
hc = bpy.data.hair_curves.new("hair")
hc.add_curves(np.diff(offsets).astype(int).tolist())
hc.position_data.foreach_set("vector", pb.ravel())
ra = hc.attributes.get("radius") or hc.attributes.new("radius", "FLOAT", "POINT")
ra.data.foreach_set("value", rad)
sa = hc.attributes.new("mf_sigma", "FLOAT_VECTOR", "CURVE")
sa.data.foreach_set("vector", np.ascontiguousarray(sig).ravel())
ho = bpy.data.objects.new("hair", hc)
sc.collection.objects.link(ho)

mat = sc_json["material"]
hm = bpy.data.materials.new("hair")
hm.use_nodes = True
nt = hm.node_tree
for n in list(nt.nodes):
    if n.type != "OUTPUT_MATERIAL":
        nt.nodes.remove(n)
h = nt.nodes.new("ShaderNodeBsdfHairPrincipled")
if hasattr(h, "model"):
    h.model = "CHIANG"
h.parametrization = "ABSORPTION"
attr = nt.nodes.new("ShaderNodeAttribute")
attr.attribute_type = "GEOMETRY"
attr.attribute_name = "mf_sigma"
nt.links.new(attr.outputs["Vector"], h.inputs["Absorption Coefficient"])
def setin(name, v):
    if name in h.inputs:
        h.inputs[name].default_value = v
    else:
        print("WARN no input", name, [i.name for i in h.inputs])
setin("Roughness", mat["roughness"])
setin("Radial Roughness", mat["radial_roughness"])
setin("Coat", 0.0)
setin("IOR", mat["ior"])
setin("Offset", math.radians(mat["tilt_deg"]))
setin("Random Roughness", 0.0)
nt.links.new(h.outputs[0], nt.nodes["Material Output"].inputs["Surface"])
hc.materials.append(hm)

for i, l in enumerate(sc_json["lights"]):
    ld = bpy.data.lights.new("sun%d" % i, "SUN")
    m = max(l["rgb"])
    ld.energy = m
    ld.color = tuple(c / m for c in l["rgb"])
    ld.angle = math.radians(2.0)
    if hasattr(ld, "use_shadow"):
        ld.use_shadow = bool(l["shadow"])
    lo = bpy.data.objects.new("sun%d" % i, ld)
    lo.rotation_mode = "QUATERNION"
    lo.rotation_quaternion = B(l["dir"]).normalized().to_track_quat("Z", "Y")
    sc.collection.objects.link(lo)

cd = bpy.data.cameras.new("cam")
cd.sensor_fit = "VERTICAL"
cd.lens_unit = "FOV"
co = bpy.data.objects.new("cam", cd)
co.rotation_mode = "QUATERNION"
sc.collection.objects.link(co)
sc.camera = co
setup_s = time.perf_counter() - t_setup

views = []
for k, v in enumerate(sc_json["views"]):
    cd.angle_y = math.radians(v["fov_deg"])
    eye, tgt = B(v["eye"]), B(v["target"])
    co.location = eye
    co.rotation_quaternion = (tgt - eye).to_track_quat("-Z", "Y")
    sc.render.filepath = os.path.join(gdir, "bl_v%d.png" % k)
    t = time.perf_counter()
    bpy.ops.render.render(write_still=True)
    views.append({"png": sc.render.filepath, "s": round(time.perf_counter() - t, 2)})
    print("HAIRLOOK view", k, views[-1])
# Noise floor (not timed): the same views again with another seed, so the
# metrics can say what Blender scores against itself.
sc.cycles.seed = 1
for k, v in enumerate(sc_json["views"]):
    cd.angle_y = math.radians(v["fov_deg"])
    eye, tgt = B(v["eye"]), B(v["target"])
    co.location = eye
    co.rotation_quaternion = (tgt - eye).to_track_quat("-Z", "Y")
    sc.render.filepath = os.path.join(gdir, "bl2_v%d.png" % k)
    bpy.ops.render.render(write_still=True)

# Hair coverage pass (not timed): meshes as holdouts, transparent film,
# alpha = hair coverage. Written as bl_a<k>.png (RGBA).
mesh_objs = [o for o in sc.objects if o.type == "MESH"]
for o in mesh_objs:
    o.is_holdout = True
sc.render.film_transparent = True
sc.render.image_settings.color_mode = "RGBA"
sc.cycles.samples = 32
sc.cycles.use_denoising = False
for k, v in enumerate(sc_json["views"]):
    cd.angle_y = math.radians(v["fov_deg"])
    eye, tgt = B(v["eye"]), B(v["target"])
    co.location = eye
    co.rotation_quaternion = (tgt - eye).to_track_quat("-Z", "Y")
    sc.render.filepath = os.path.join(gdir, "bl_a%d.png" % k)
    bpy.ops.render.render(write_still=True)
json.dump({"groom": sc_json["groom"], "strands": int(nc), "points": int(npnt), "samples": samples,
           "denoise": denoise, "threads": threads, "size": size, "setup_s": round(setup_s, 2),
           "blender": bpy.app.version_string, "views": views},
          open(os.path.join(gdir, "bl_run.json"), "w"), indent=1)
print("HAIRLOOK done", sc_json["groom"])
