# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Incline test of Blender's cloth friction (black box, public Python API
# only), for bench-blender/README.md "Cloth friction". A square cloth patch
# (side a, edge h) lies on a flat collider tilted by theta about the x axis
# (gravity -Z), at the bench rows' cloth: default stiffness, vertex mass m,
# quality 5, collision distance 5 mm, collider outer thickness 1 mm, the
# cloth's own friction at its default. Swept: the COLLIDER's cloth friction
# (`collision.cloth_friction`; the bench rows leave it at its default 5).
# The cloth's `collision_settings.friction` is a separate knob (clfr=...):
# measured, it changes nothing in this test.
#
# Per run: one FRIC line (the patch centroid's travel down the slope, its
# speed over frames 12..24 and over the last 24 frames, its mean gap to the
# plane) and, with out=path, a JSON line with the travel at every frame.
# Without angles=..., per friction: the steepest angle where the patch
# stays put (speed over the last 24 frames below 1 cm/s, the bench's rest
# speed; a 5-degree scan, then bisection until the bracket is at most 0.3
# degree, which ends at 0.16 degree) and slide runs 2, 5, 10, 20 degrees
# above.
# theta=-1 (in angles) is free fall with no collider (Blender's air drag).
#   blender -b --factory-startup --python friction.py -- \
#       colfr(comma) [clfr=default] [cq=2] [frames=96] [m=0.3] [a=0.1] [h=0.01] \
#       [angles=comma] [out=path.jsonl]
# Clean-room note: our own code; Blender is driven only through its public
# Python API.
import json, math, os, sys
import bpy
import numpy as np

args = sys.argv[sys.argv.index("--") + 1:]
colfrs = [float(x) for x in args[0].split(",")]
kw = dict(a.split("=", 1) for a in args[1:])
clfr = float(kw["clfr"]) if "clfr" in kw else None
cq = int(kw.get("cq", 2))
frames = int(kw.get("frames", 96))
mass = float(kw.get("m", 0.3))
side = float(kw.get("a", 0.1))
h = float(kw.get("h", 0.01))
fixed_angles = [float(x) for x in kw["angles"].split(",")] if "angles" in kw else None
out = open(kw["out"], "a") if "out" in kw else None
# Below its breakaway angle Blender's patch creeps at a steady speed (0.5 to
# 0.7 mm/s per degree at collision quality 2, about 0.1 at 5, whatever the
# friction), so "stays put" means below
# the bench's rest speed: 1 cm/s over the last second.
STILL = 0.01  # m/s
FPS = 24.0

bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.fps = int(FPS); sc.render.fps_base = 1.0
sc.frame_start = 1; sc.frame_end = frames + 1
sc.use_gravity = True; sc.gravity = (0.0, 0.0, -9.81)
printed_defaults = False


def run(colfr, theta_deg):
    global printed_defaults
    free_fall = theta_deg < 0
    th = math.radians(max(theta_deg, 0.0))
    c, s = math.cos(th), math.sin(th)
    # Slope frame: u along x, v up the slope, n the plane's normal.
    U = np.array([1.0, 0.0, 0.0]); V = np.array([0.0, c, s]); N = np.array([0.0, -s, c])
    L = 12.0
    po = pm = None
    if not free_fall:
        pv = [tuple((i - 0.5) * 2.0 * U + (1.0 - 2 * L * j / 40) * V) for j in range(41) for i in range(2)]
        pf = [(j * 2, (j + 1) * 2, (j + 1) * 2 + 1, j * 2 + 1) for j in range(40)]
        pm = bpy.data.meshes.new("plane"); pm.from_pydata(pv, [], pf); pm.update()
        po = bpy.data.objects.new("plane", pm); sc.collection.objects.link(po)
        po.modifiers.new("Collision", "COLLISION")
        default_colfr = po.collision.cloth_friction
        po.collision.thickness_outer = 0.001
        po.collision.cloth_friction = colfr
    n = int(round(side / h))
    # The patch starts centred on the origin: single-precision positions
    # far from it (measured: 11 m) round away the small per-step speed
    # changes of a slow slide near breakaway, and both solvers then show
    # speed plateaus and false sticking.
    v0 = -side / 2
    off = 0.006
    cv = [tuple((-side / 2 + i * h) * U + (v0 + j * h) * V + off * N) for j in range(n + 1) for i in range(n + 1)]
    cf = [(j * (n + 1) + i, j * (n + 1) + i + 1, (j + 1) * (n + 1) + i + 1, (j + 1) * (n + 1) + i)
          for j in range(n) for i in range(n)]
    cm = bpy.data.meshes.new("patch"); cm.from_pydata(cv, [], cf); cm.update()
    co_ = bpy.data.objects.new("patch", cm); sc.collection.objects.link(co_)
    mod = co_.modifiers.new("Cloth", "CLOTH"); st = mod.settings
    st.quality = 5; st.mass = mass; st.time_scale = 1.0
    cs = mod.collision_settings
    cs.use_collision = not free_fall; cs.collision_quality = cq; cs.distance_min = 0.005
    cs.use_self_collision = False
    if not printed_defaults and po is not None:
        printed_defaults = True
        print("FRIC defaults: collider cloth_friction %.3g, collider damping %.3g, cloth friction %.3g (range [0, %g]), "
              "cloth air_damping %.3g, impulse_clamp %.3g" % (
                  default_colfr, po.collision.damping, cs.friction,
                  type(cs).bl_rna.properties["friction"].hard_max, st.air_damping, cs.impulse_clamp))
    if clfr is not None:
        cs.friction = clfr
    mod.point_cache.frame_start = 1; mod.point_cache.frame_end = frames + 1
    sv, gaps = [], []
    for f in range(1, frames + 2):
        sc.frame_set(f)
        dg = bpy.context.evaluated_depsgraph_get(); e = co_.evaluated_get(dg); m = e.to_mesh()
        co = np.empty(len(m.vertices) * 3, dtype=np.float32); m.vertices.foreach_get("co", co)
        e.to_mesh_clear()
        co = co.reshape(-1, 3).astype(np.float64)
        cen = co.mean(0)
        sv.append(-(cen @ V) if not free_fall else -cen[2])  # travel down the slope (or down)
        gaps.append(float((co @ N).mean()))
    bpy.data.objects.remove(co_, do_unlink=True); bpy.data.meshes.remove(cm)
    if po is not None:
        bpy.data.objects.remove(po, do_unlink=True); bpy.data.meshes.remove(pm)
    sv = np.array(sv) - sv[0]
    v_early = (sv[24] - sv[12]) / (12 / FPS)
    v_late = (sv[frames] - sv[frames - 24]) / (24 / FPS)
    print("FRIC colfr %g clfr %s cq %d m %g h %g theta %.2f travel %.5f v_early %.5f v_late %.5f gap %.5f" % (
        colfr, "default" if clfr is None else "%g" % clfr, cq, mass, h, theta_deg, sv[frames], v_early, v_late,
        gaps[-1] if not free_fall else float("nan")))
    sys.stdout.flush()
    if out:
        out.write(json.dumps({"side": "blender", "colfr": colfr, "clfr": clfr, "cq": cq, "m": mass, "h": h,
                              "a": side, "theta": theta_deg, "fps": FPS, "s": [round(x, 6) for x in sv],
                              "gap": gaps[-1]}) + "\n")
        out.flush()
    return v_late


for fr in colfrs:
    if fixed_angles is not None:
        for a in fixed_angles:
            run(fr, a)
        continue
    lo, hi = None, None
    for a in range(0, 90, 5):
        if run(fr, float(a)) < STILL:
            lo = float(a)
        else:
            hi = float(a)
            break
    if lo is None:
        print("FRIC_CRIT colfr %g stick_angle <0 (slides at 0)" % fr); continue
    if hi is None:
        print("FRIC_CRIT colfr %g stick_angle >=85" % fr); continue
    while hi - lo > 0.3:
        mid = 0.5 * (lo + hi)
        if run(fr, mid) < STILL:
            lo = mid
        else:
            hi = mid
    print("FRIC_CRIT colfr %g cq %d m %g h %g stick_angle %.2f slide_from %.2f tan %.4f" % (
        fr, cq, mass, h, lo, hi, math.tan(math.radians(0.5 * (lo + hi)))))
    for d in (2.0, 5.0, 10.0, 20.0):
        if hi + d < 89:
            run(fr, hi + d)
sys.stdout.flush(); os._exit(0)
