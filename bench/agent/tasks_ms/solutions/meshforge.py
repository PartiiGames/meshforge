# SPDX-License-Identifier: MIT OR Apache-2.0
"""Hand-made meshforge solutions of the multi-step tasks (dry runs of the checks; never shown
to an agent). SOLUTIONS[task] = one entry per step: a list of JSON commands, or "weights"."""
import math


def cube(name, center, size):
    return [{"op": "create_primitive", "kind": "cube", "name": name, "size": 1, "center": center},
            {"op": "transform", "object": name, "target": "object", "scale": size, "pivot": "bbox_center"}]


def cut(obj, cutter):
    return [{"op": "boolean", "object": obj, "with": cutter, "mode": "difference"}, {"op": "delete_object", "object": cutter}]


def cyl(name, center, r, h, seg=32, rot=None):
    c = [{"op": "create_primitive", "kind": "cylinder", "name": name, "radius": r, "height": h, "segments": seg, "center": center}]
    if rot:
        c.append({"op": "transform", "object": name, "target": "object", "rotate_deg": rot, "pivot": "bbox_center"})
    return c


def rounded_rect(hx, hz, r, n=8):
    pts = []
    for cx, cz, a0 in ((hx - r, hz - r, 0), (-hx + r, hz - r, 90), (-hx + r, -hz + r, 180), (hx - r, -hz + r, 270)):
        for i in range(n + 1):
            a = math.radians(a0 + 90 * i / n)
            pts.append([round(cx + r * math.cos(a), 6), round(cz + r * math.sin(a), 6)])
    return pts


arc = [[140 + 60 * math.sin(math.radians(a)), 80 - 60 * math.cos(math.radians(a)), 0] for a in range(6, 90, 6)]
stadium = [[16 + 4 * math.cos(math.radians(a)), 40 + 4 * math.sin(math.radians(a))] for a in range(-90, 91, 10)] + \
          [[-16 + 4 * math.cos(math.radians(a)), 40 + 4 * math.sin(math.radians(a))] for a in range(90, 271, 10)]

SOLUTIONS = {
    "ms_mug": [
        [{"op": "delete_object", "object": "body"},
         {"op": "revolve", "name": "body", "segments": 48,
          "profile": [[0, 0], [0.04, 0], [0.04, 0.13], [0.035, 0.13], [0.035, 0.006], [0, 0.006]]},
         {"op": "transform", "object": "handle", "target": "object", "translate": [0, 0.015, 0]}],
        [{"op": "delete_object", "object": "handle"},
         {"op": "pipe", "name": "handle", "radius": 0.006, "segments": 32, "closed": True,
          "path": [[0.036, 0.03, 0], [0.058, 0.03, 0], [0.066, 0.04, 0], [0.066, 0.09, 0], [0.058, 0.10, 0], [0.036, 0.10, 0]]}],
        [{"op": "transform", "object": "handle", "target": "object", "rotate_deg": [0, 180, 0], "pivot": "origin"}]],
    "ms_cabinet": [
        cube("cut", [0, 0.675, 0.05], [0.5, 0.15, 0.4]) + cut("cabinet", "cut"),
        cube("drawer", [0, 0.675, 0.025], [0.49, 0.14, 0.35]) + cube("knob", [0, 0.675, 0.215], [0.03, 0.03, 0.03]),
        [{"op": "transform", "object": o, "target": "object", "translate": [0, 0, 0.25]} for o in ("drawer", "knob")]],
    "ms_sword": [
        [{"op": "transform", "object": "blade", "target": "object", "scale": [1, 4 / 3, 1], "pivot": [0, 0.2, 0]}],
        cube("guard", [0, 0.19, 0], [0.22, 0.03, 0.03]),
        [{"op": "delete_object", "object": "blade"},
         {"op": "sweep", "name": "blade", "path": [[0, 0, -0.004], [0, 0, 0.004]], "up": [0, 1, 0],
          "profile": [[-0.025, 0.2], [0.025, 0.2], [0.025, 0.9], [0, 1.0], [-0.025, 0.9]]}]],
    "ms_box_lid": [
        cube("cut", [0, 37, 0], [92, 66, 62]) + cut("box", "cut"),
        cube("lid", [0, 62.5, 0], [100, 5, 70]),
        cyl("hole", [0, 62.5, 0], 10, 20) + cut("lid", "hole")],
    "ms_house": [
        cube("w1", [1.5, 1.5, 2.4], [1, 1, 0.4]) + cube("w2", [-1.5, 1.5, 2.4], [1, 1, 0.4]) +
        cube("w3", [1.5, 1.5, -2.4], [1, 1, 0.4]) + cube("w4", [-1.5, 1.5, -2.4], [1, 1, 0.4]) +
        [{"op": "join", "objects": ["w1", "w2", "w3", "w4"], "name": "win"}] + cut("walls", "win"),
        cube("door", [0, 1.2, 2.4], [1, 2, 0.4]) + cut("walls", "door") + cube("chimney", [1.5, 4.75, -1.0], [0.6, 1.5, 0.6]),
        [{"op": "transform", "object": o, "target": "object", "scale": 1.5, "pivot": "origin"} for o in ("walls", "roof", "chimney")]],
    "ms_table": [
        [{"op": "transform", "object": "top", "target": "object", "translate": [0, -0.1, 0]}] +
        [{"op": "transform", "object": f"leg_{k}", "target": "object", "scale": [1, 6 / 7, 1], "pivot": "origin"} for k in range(1, 5)],
        [{"op": "delete_object", "object": "top"},
         {"op": "sweep", "name": "top", "path": [[0, 0.60, 0], [0, 0.65, 0]], "profile": rounded_rect(0.8, 0.45, 0.05)}],
        cube("shelf", [0, 0.135, 0], [1.3, 0.03, 0.7])],
    "ms_pipe": [
        [{"op": "delete_object", "object": "pipe"},
         {"op": "pipe", "name": "pipe", "radius": 20, "inner_radius": 15, "segments": 48,
          "path": [[0, 20, 0], [140, 20, 0]] + arc + [[200, 80, 0], [200, 300, 0]]}],
        cyl("flange", [200, 295, 0], 45, 10, 64) + cyl("bore", [200, 295, 0], 15, 12, 48) + cut("flange", "bore")],
    "ms_robot_arm": [cube("claw", [0, 1.075, 0], [0.2, 0.15, 0.1]), "weights"],
    "ms_chair": [
        cube("arm_left", [-0.2, 0.65, 0], [0.05, 0.04, 0.4]) + cube("arm_right", [0.2, 0.65, 0], [0.05, 0.04, 0.4]) +
        cube("post_left", [-0.2, 0.56, 0], [0.03, 0.18, 0.03]) + cube("post_right", [0.2, 0.56, 0], [0.03, 0.18, 0.03]),
        [{"op": "transform", "object": "backrest", "target": "object", "scale": [1, 0.63 / 0.43, 1], "pivot": [0, 0.47, 0]}]],
    "ms_fence": [
        [{"op": "duplicate", "object": "post_1", "name": "post_3", "translate": [4, 0, 0]}] +
        [{"op": "transform", "object": r, "target": "object", "scale": [4.1 / 2.1, 1, 1], "pivot": [-0.05, 0, 0]} for r in ("rail_1", "rail_2")] +
        [{"op": "duplicate", "object": f"picket_{k}", "name": f"picket_{k + 9}", "translate": [2, 0, 0]} for k in range(1, 10)],
        [{"op": "delete_object", "object": f"picket_{k}"} for k in range(2, 19, 2)]],
    "ms_bracket": [
        cyl("h1", [25, 4, -10], 4, 20) + cut("bracket", "h1") + cyl("h2", [-25, 4, -10], 4, 20) + cut("bracket", "h2"),
        [{"op": "sweep", "name": "slot", "path": [[0, 0, 18], [0, 0, 34]], "up": [0, 1, 0], "profile": stadium}] + cut("bracket", "slot"),
        cube("corner", [0, 58.5, 28.5], [84, 5, 5]) + cyl("round", [0, 56, 26], 4, 86, 64, [0, 0, 90]) +
        [{"op": "boolean", "object": "corner", "with": "round", "mode": "difference"}, {"op": "delete_object", "object": "round"}] +
        cut("bracket", "corner")],
}

def _a(kind, name, x, z, **kw):
    return {"op": "asset", "kind": kind, "name": name, "center": [x, kw.pop("y", 0), z], **kw}


CH = [(-3, -0.8), (-3, 0.8), (0, -0.8), (0, 0.8), (3, -0.8), (3, 0.8)]
SOLUTIONS["ms_tavern"] = [
    [_a("table", f"table_{k + 1}", x, 0) for k, x in enumerate((-3, 0, 3))],
    [_a("chair", f"chair_{k + 1}", x, z, rotate_deg=180 if z > 0 else 0) for k, (x, z) in enumerate(CH)],
    [_a("barrel", f"barrel_{k + 1}", x, z) for k, (x, z) in enumerate([(4.2, 3.2), (3.4, 3.2), (4.2, 2.4), (3.4, 2.4)])],
    [_a("crate", "crate_1", -4.2, -3.2), _a("crate", "crate_2", -3.4, -3.2), _a("crate", "crate_3", -4.2, -3.2, y=0.6)],
    [{"op": "transform", "object": o, "target": "object", "translate": [1, 0, 0]} for o in ("table_2", "chair_3", "chair_4")],
    [{"op": "delete_object", "object": "table_3"}, _a("table", "table_3", 3, 0, shape="round", size=[1.2, 0.75, 1.2])],
    [{"op": "transform", "object": o, "target": "object", "rotate_deg": [0, 90, 0], "pivot": "bbox_center"} for o in ("chair_1", "chair_2")],
    [{"op": "delete_object", "object": f"barrel_{k + 1}"} for k in range(4)] +
    [_a("barrel", f"barrel_{k + 1}", x, z, size=[0.6, 1.1, 0.6]) for k, (x, z) in enumerate([(4.2, 3.2), (3.4, 3.2), (4.2, 2.4), (3.4, 2.4)])],
    [{"op": "delete_object", "object": "chair_6"}, {"op": "delete_object", "object": "crate_2"}],
    [_a("table", "table_4", -3, 2.6), _a("chair", "chair_7", -3, 1.8), _a("chair", "chair_8", -3, 3.4, rotate_deg=180)],
    [{"op": "delete_object", "object": "table_1"}, _a("table", "table_1", -3, 0, size=[1.6, 0.85, 0.9])],
    [_a("house", "house", 0, -9, size=[6, 5.5, 5])],
]
