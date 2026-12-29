# SPDX-License-Identifier: MIT OR Apache-2.0
#
# meshforge vs Blender: bone constraints and inverse kinematics evaluated
# over a frame range (rig_eval) and baked to an action (rig_bake). Imported
# by blender_bench.py, which merges OPS into its own table. The module
# tables mirror crates/meshforge-bench/src/rig.rs.
#
# Clean-room note: our own code; it drives Blender only through its public
# Python API (bpy, mathutils), with constraint names and properties taken
# from the Blender manual and Python API reference. No Blender source code
# was read or copied.

import math

import bpy
from mathutils import Matrix, Vector

import __main__ as bb  # blender_bench.py, run as the script

PITCH = 6.0
FRAME_PITCH = 10.0

# name, parent, head, pose rotation (Euler degrees), bone length (+Y)
TYPES = [
    ("root", "", (0, 0, 0), (0, 0, 0)),
    ("ctrl", "root", (1.2, 1.5, 0.4), (0, 0, 0)),
    ("a", "root", (0, 1, 0), (0, 0, 0)),
    ("b", "root", (0, 1, 1), (10, 0, 0)),
    ("c", "root", (0, 1, 2), (0, 0, 0)),
    ("d", "root", (1, 1, 3), (0, 0, 15)),
    ("e", "root", (1, 1, 4), (0, 25, 0)),
    ("f", "root", (1, 1, 5), (50, 0, 0)),
    ("g", "root", (0, 0.5, 1), (0, 0, 0)),
    ("h", "root", (0, 0.5, 2), (0, 0, 0)),
    ("i", "root", (0, 0.5, 3), (0, 0, 0)),
    ("j", "root", (2, 0.5, 1), (0, 0, 0)),
]
TWO_BONE = [
    ("root", "", (0, 0, 0), (0, 0, 0)),
    ("ctrl", "root", (1, 2, 0), (0, 0, 0)),
    ("pole", "root", (0, 2, 3), (0, 0, 0)),
    ("upper", "root", (0, 1, 0), (0, 0, 0)),
    ("lower", "upper", (0, 2, 0), (-20, 0, 0)),
    ("hand", "lower", (0, 3, 0), (0, 0, 0)),
]
CHAIN = [("root", "", (0, -0.5, 0), (0, 0, 0)), ("ctrl", "root", (1.2, 2, 0.3), (0, 0, 0)),
         ("c0", "root", (0, 0, 0), (0, 0, 0))]
CHAIN += [("c%d" % i, "c%d" % (i - 1), (0, 0.5 * i, 0), (4, 0, 0)) for i in range(1, 8)]
CHAIN += [("tip", "c7", (0, 4, 0), (0, 0, 0))]

MODULES = {
    # joints, compared joints, rotations compared, bone length
    "types": (TYPES, "abcdefghij", True, 1.0),
    "two_bone": (TWO_BONE, ("upper", "lower", "hand"), False, 1.0),
    "chain": (CHAIN, ("tip",), False, 0.5),
}

MARKER = [(0, 0, 0), (0.1, 0, 0), (0, 0.2, 0), (0, 0, 0.3)]
MARKER_FACES = [(0, 2, 1), (0, 1, 3), (1, 2, 3), (2, 0, 3)]


def constrain(arm, module, k):
    pb = arm.pose.bones

    def new(bone, kind, target="ctrl", **kw):
        c = pb["%s_%d" % (bone, k)].constraints.new(kind)
        if target:
            c.target = arm
            c.subtarget = "%s_%d" % (target, k)
        for key, v in kw.items():
            setattr(c, key, v)
        return c

    if module == "types":
        new("a", "COPY_LOCATION", influence=0.5)
        new("b", "COPY_ROTATION")
        new("c", "COPY_TRANSFORMS")
        ends = {"%s_%s" % (m, a): v for a in "xyz" for m, v in (("min", 0.9), ("max", 1.1))}
        uses = {"use_%s_%s" % (m, a): True for a in "xyz" for m in ("min", "max")}
        new("c", "LIMIT_SCALE", None, owner_space="LOCAL", **ends, **uses)
        new("d", "LIMIT_LOCATION", None, use_min_y=True, use_max_y=True, min_y=0.2, max_y=0.9)
        new("e", "COPY_SCALE")
        r = math.radians(20)
        new("f", "LIMIT_ROTATION", None, owner_space="LOCAL", use_limit_x=True, use_limit_y=True,
            use_limit_z=True, min_x=-r, max_x=r)
        new("g", "DAMPED_TRACK", track_axis="TRACK_Y")
        new("h", "TRACK_TO", track_axis="TRACK_Y", up_axis="UP_Z")
        new("i", "STRETCH_TO", rest_length=1.5, volume="VOLUME_XZX", keep_axis="SWING_Y")
        new("j", "CHILD_OF", inverse_matrix=Matrix.Identity(4))
    else:
        # Blender's chain ends at the tail of the bone the constraint is on.
        two = module == "two_bone"
        c = new("lower" if two else "c7", "IK", chain_count=2 if two else 8, use_stretch=False)
        if two:
            c.pole_target = arm
            c.pole_subtarget = "pole_%d" % k
            # The pole angle that turns the elbow towards the pole for bones
            # whose rest axes are the world's.
            c.pole_angle = math.radians(90)


class RigEval:
    impl = "bone constraints on one armature: scene.frame_set for every frame (animation and pose evaluation, nothing read back)"
    baked = False

    def __init__(self, base, case):
        self.p = p = case["op_params"]
        self.case = case
        self.module = p["module"]
        self.joints, self.shown, self.oriented, length = MODULES[self.module]
        self.copies, self.last = p["copies"], p["frames"] - 1
        arm_data = bpy.data.armatures.new("rig")
        self.arm = arm = bpy.data.objects.new("rig", arm_data)
        bpy.context.scene.collection.objects.link(arm)
        bpy.context.view_layer.objects.active = arm
        arm.select_set(True)
        bpy.ops.object.mode_set(mode="EDIT")
        for k in range(self.copies):
            for name, parent, head, _ in self.joints:
                b = arm_data.edit_bones.new("%s_%d" % (name, k))
                b.head = (head[0] + PITCH * k, head[1], head[2])
                b.tail = (head[0] + PITCH * k, head[1] + length, head[2])
                b.roll = 0.0
                if parent:
                    b.parent = arm_data.edit_bones["%s_%d" % (parent, k)]
        bpy.ops.object.mode_set(mode="POSE")
        for k in range(self.copies):
            for name, _, _, rot in self.joints:
                pb = arm.pose.bones["%s_%d" % (name, k)]
                pb.rotation_mode = "XYZ"
                pb.rotation_euler = [math.radians(a) for a in rot]
            w = 1.0 + 0.5 * k / self.copies
            self.key("root_%d" % k, 0, rot=(0, 0, 0))
            self.key("root_%d" % k, self.last, rot=(0, 40 * w, 0))
            self.key("ctrl_%d" % k, 0, (0, 0, 0), (0, 0, 0), (1, 1, 1))
            self.key("ctrl_%d" % k, self.last, (-0.8 * w, 0.4 * w, 0.5 * w), (0, 0, 60 * w), (1.3, 1.3, 1.3))
            constrain(arm, self.module, k)
        self.action = arm.animation_data.action
        for c in self.curves(self.action):
            for q in c.keyframe_points:
                q.interpolation = "LINEAR"
        self.slot = getattr(arm.animation_data, "action_slot", None)
        sc = bpy.context.scene
        sc.frame_start, sc.frame_end = 0, self.last
        sc.frame_set(0)

    @staticmethod
    def curves(action):
        if hasattr(action, "layers") and action.layers:
            for layer in action.layers:
                for strip in layer.strips:
                    for bag in strip.channelbags:
                        yield from bag.fcurves
        else:
            yield from action.fcurves

    def key(self, bone, frame, loc=None, rot=None, scale=None):
        pb = self.arm.pose.bones[bone]
        for path, v in (("location", loc), ("rotation_euler", rot), ("scale", scale)):
            if v is not None:
                setattr(pb, path, [math.radians(x) for x in v] if path == "rotation_euler" else v)
                pb.keyframe_insert(path, frame=frame)

    def prepare(self, i):
        bpy.context.scene.frame_set(self.last)

    def run(self):
        sc = bpy.context.scene
        for f in range(self.last + 1):
            sc.frame_set(f)

    def sample(self):
        """Marker mesh of the compared frames and the worst IK miss."""
        pos, faces, worst = [], [], 0.0
        frames = [0, self.last // 3, 2 * self.last // 3, self.last]
        pb = self.arm.pose.bones
        for f in range(self.last + 1):
            bpy.context.scene.frame_set(f)
            if self.module != "types":
                tip = self.shown[-1]
                for k in range(self.copies):
                    worst = max(worst, (pb["%s_%d" % (tip, k)].head - pb["ctrl_%d" % k].head).length)
            if f not in frames:
                continue
            z = Vector((0, 0, FRAME_PITCH * frames.index(f)))
            for k in range(self.copies):
                for name in self.shown:
                    m = pb["%s_%d" % (name, k)].matrix
                    base = len(pos)
                    for i, v in enumerate(MARKER):
                        if self.oriented:
                            q = m @ Vector(v)
                        else:
                            q = m.translation.copy()
                            if i:
                                q[i - 1] += 0.1 * i
                        pos.append(q + z)
                    faces += [tuple(base + i for i in t) for t in MARKER_FACES]
        return pos, faces, worst

    def result(self):
        if not hasattr(self, "_result"):
            pos, faces, self.worst = self.sample()
            me = bpy.data.meshes.new("markers")
            me.from_pydata(pos, [], faces)
            self._result = me
        return self._result

    def dump(self, path):
        bb.write_meshfile(path, self.result())

    def finish(self):
        me = self.result()
        x = {"joints": len(self.arm.pose.bones), "frames": self.last + 1,
             "constraints": sum(len(b.constraints) for b in self.arm.pose.bones)}
        if self.module != "types":
            x["tip_error_max"] = self.worst
        return bb.mesh_counts(me), x


class RigBake(RigEval):
    impl = "bpy.ops.nla.bake (pose, visual keying, every frame, constraints kept, new action)"

    def run(self):
        bpy.ops.nla.bake(frame_start=0, frame_end=self.last, step=1, only_selected=False,
                         visual_keying=True, clear_constraints=False, clear_parents=False,
                         use_current_action=False, clean_curves=False, bake_types={"POSE"})

    def finish(self):
        ad = self.arm.animation_data
        baked = ad.action
        if not hasattr(self, "_result"):
            # The baked action shown without the constraints.
            cs = [c for b in self.arm.pose.bones for c in b.constraints]
            for c in cs:
                c.mute = True
            self.result()
            for c in cs:
                c.mute = False
        out = super().finish()
        ad.action = self.action
        if self.slot is not None:
            ad.action_slot = self.slot
        if baked is not self.action:
            bpy.data.actions.remove(baked)
        return out

    def dump(self, path):
        # finish() of the warm-up repeat made the markers.
        bb.write_meshfile(path, self.result())


OPS = {
    "rig_eval": {"default": RigEval},
    "rig_bake": {"default": RigBake},
}
