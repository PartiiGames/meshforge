#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Writes tasks_ms/*.json, the multi-step edit tasks of run 3. Every limit a check uses is
stated in the step text (no hidden limits); expected volumes are computed here from the stated
dimensions. Run: python3 tasks_ms/build_tasks.py"""
import json
import math
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from agentbench.limits import checked_limits  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))
PI = math.pi
M_UNITS = ('Units are metres. "Up" is the vertical axis (+Y in the exported file); the ground is up = 0. '
           'Every part must stay a closed solid (watertight, normals facing out). Round parts use at least 32 segments. '
           'Exact sizes and positions are checked to within 2 mm at least, volumes to within 1% at least; ranges are checked as given.')
MM_UNITS = ('Units are millimetres (1 unit = 1 mm). "Up" is the vertical axis (+Y in the exported file); the ground is '
            'up = 0. Every part must stay a closed solid (watertight, normals facing out). Round parts and holes use '
            'at least 32 segments. Exact sizes and positions are checked to within 0.2 mm at least, volumes to within 1% at '
            'least; ranges are checked as given.')
KEEP = " Keep every other object and every object name as they are."


def box(lo, hi):
    return (hi[0] - lo[0]) * (hi[1] - lo[1]) * (hi[2] - lo[2])


def T(id_, title, units, start_text, steps, kind="edit"):
    return {"id": id_, "weights": any(st == "weights" or "automatic weights" in st["prompt"] for st in steps), "kind": kind, "title": title, "units": units, "start_text": start_text,
            "units_text": M_UNITS if units == "m" else MM_UNITS, "steps": steps}


tasks = []

# 1 mug ------------------------------------------------------------------------------------------
cup = lambda h: PI * (0.04 ** 2 * h - 0.035 ** 2 * (h - 0.006))
body13 = {"watertight": True, "genus": {"eq": 0}, "bbox": {"size": [0.08, 0.13, 0.08], "tol_abs": 0.002},
          "volume": {"value": round(cup(0.13), 9), "tol_rel": 0.03}, "ranges": {"min": [None, [-0.002, 0.002], None]}}
tasks.append(T("ms_mug", "Mug edits", "m",
    "The scene holds a mug: `body`, an open-topped round cup 8 cm across (4 cm outer radius) and 10 cm tall with a 5 mm "
    "wall and a 6 mm floor, standing on the ground centred on the vertical axis; and `handle`, a round ring handle on "
    "the +X side, centred at height 5 cm.",
    [{"prompt": "Make the mug 3 cm taller: `body` becomes 13 cm tall with the same 4 cm outer radius, 5 mm wall and "
                "6 mm floor, still open at the top and standing on the ground. Move `handle` up so its centre is at "
                "height 6.5 cm (half the new body height), still on the +X side." + KEEP,
      "score": {"watertight": True, "ground": {"tol": 0.002}, "ranges": {"size": [None, [0.128, 0.132], None]},
                "nodes": {"body": body13, "handle": {"watertight": True, "ranges": {"center": [[0.04, 0.08], [0.062, 0.068], [-0.003, 0.003]]}}}}},
     {"prompt": "Replace the round handle with a squarer, D-shaped handle, still one object named `handle`: a single "
                "closed solid with exactly one opening for the fingers (one loop, no other holes), 7-9 cm tall, reaching "
                "2.5-4 cm out beyond the body's outer wall (so its outermost point is at x = 0.065-0.080 m), centred at "
                "height 6.5 cm on the +X side and centred front to back (z = 0)." + KEEP,
      "score": {"watertight": True, "nodes": {"body": body13, "handle": {"watertight": True, "components": {"eq": 1}, "genus": {"eq": 1},
                "ranges": {"size": [None, [0.07, 0.09], None], "max": [[0.065, 0.080], None, None],
                           "center": [None, [0.06, 0.07], [-0.003, 0.003]]}}}}},
     {"prompt": "Move the handle to the opposite side: mirror `handle` to the -X side of the body (same shape, same "
                "height, outermost point now at x = -0.080 to -0.065 m)." + KEEP,
      "score": {"watertight": True, "nodes": {"body": body13, "handle": {"watertight": True, "components": {"eq": 1}, "genus": {"eq": 1},
                "ranges": {"size": [None, [0.07, 0.09], None], "min": [[-0.080, -0.065], None, None],
                           "max": [[-0.045, 0.0], None, None], "center": [None, [0.06, 0.07], [-0.003, 0.003]]}}}}}]))

# 2 cabinet --------------------------------------------------------------------------------------
cab0 = box((-0.3, 0, -0.2), (0.3, 0.8, 0.2))
cab1 = cab0 - 0.50 * 0.15 * 0.35
cabinet1 = {"watertight": True, "components": {"eq": 1}, "genus": {"eq": 0}, "bbox": {"size": [0.6, 0.8, 0.4], "tol_abs": 0.002},
            "volume": {"value": round(cab1, 6), "tol_rel": 0.01}, "outside_points": [[0.0, 0.675, 0.15]], "inside_points": [[0.0, 0.4, 0.0]]}
drawer = lambda dz: {"watertight": True, "bbox": {"size": [0.49, 0.14, 0.35], "tol_abs": 0.003},
                     "ranges": {"center": [[-0.003, 0.003], [0.672, 0.678], [0.025 + dz - 0.003, 0.025 + dz + 0.003]]}}
knob = lambda dz: {"watertight": True, "ranges": {"size": [[0.02, 0.04], [0.02, 0.04], None], "max": [None, None, [0.22 + dz, 0.24 + dz]],
                                                  "center": [[-0.245, 0.245], [0.605, 0.745], None]}}
tasks.append(T("ms_cabinet", "Cabinet drawer", "m",
    "The scene holds `cabinet`, a solid box 0.6 m wide (X), 0.8 m tall and 0.4 m deep (Z) standing on the ground, "
    "centred on the origin; its front is the +Z face (z = 0.2 m).",
    [{"prompt": "Cut a drawer opening into the cabinet's front: a rectangular pocket 0.50 m wide, 0.15 m tall and "
                "0.35 m deep (going in from the front face), centred left-right, spanning heights 0.60-0.75 m. "
                "`cabinet` stays one closed solid with the same outside size.",
      "score": {"watertight": True, "nodes": {"cabinet": cabinet1}}},
     {"prompt": "Add a drawer that fills the opening with 5 mm clearance on every side: a closed box named `drawer`, "
                "0.49 m wide, 0.14 m tall and 0.35 m deep, centred in the opening (centre at x = 0, height 0.675 m) "
                "with its front flush with the cabinet front (z = 0.2 m). Add a knob named `knob` on the drawer front: "
                "a closed solid 2-4 cm wide and 2-4 cm tall, sticking out so its front is at z = 0.22-0.24 m, placed "
                "within the drawer front's outline." + KEEP,
      "score": {"watertight": True, "nodes": {"cabinet": cabinet1, "drawer": drawer(0), "knob": knob(0)}}},
     {"prompt": "Pull the drawer open: move `drawer` and `knob` together 0.25 m forward (+Z). Nothing else changes." + KEEP,
      "score": {"watertight": True, "nodes": {"cabinet": cabinet1, "drawer": drawer(0.25), "knob": knob(0.25)}}}]))

# 3 sword ----------------------------------------------------------------------------------------
blade8 = {"watertight": True, "ranges": {"min": [None, [0.198, 0.202], None], "max": [None, [0.998, 1.002], None],
                                         "size": [[0.048, 0.052], None, [0.006, 0.010]]}}
guard = {"watertight": True, "ranges": {"size": [[0.20, 0.24], [0.02, 0.04], [0.0, 0.04]], "max": [None, [0.20, 0.22], None],
                                        "center": [[-0.005, 0.005], None, [-0.005, 0.005]]}}
tasks.append(T("ms_sword", "Sword edits", "m",
    "The scene holds a sword standing upright on its pommel, tip up: `pommel`, a sphere 6 cm across sitting on the "
    "ground; `grip`, a cylinder 3 cm across from height 0.05 to 0.20 m; and `blade`, a flat box 5 cm wide (X), 8 mm "
    "thick (Z) from height 0.20 to 0.80 m. Front to back is Z.",
    [{"prompt": "Make the blade 0.2 m longer: `blade` keeps its base at 0.20 m, its 5 cm width and 8 mm thickness, and "
                "its top moves up to 1.00 m." + KEEP,
      "score": {"watertight": True, "ground": {"tol": 0.002}, "ranges": {"size": [None, [0.998, 1.002], None]}, "nodes": {"blade": blade8}}},
     {"prompt": "Add a crossguard named `guard` where the blade meets the grip: a closed solid 0.20-0.24 m wide "
                "(along X, across the blade's width), 2-4 cm tall, at most 4 cm thick front to back (Z), centred on the "
                "sword's axis, with its top at height 0.20-0.22 m. The whole sword must stay at most 8 cm thick front "
                "to back." + KEEP,
      "score": {"watertight": True, "ground": {"tol": 0.002}, "ranges": {"size": [None, None, [0.0, 0.08]]},
                "nodes": {"blade": blade8, "guard": guard}}},
     {"prompt": "Give the blade a pointed tip: over its top 10 cm (heights 0.90-1.00 m) the blade narrows to a point; "
                "at 5 mm below the top (height 0.995 m) the whole sword is at most 1 cm wide, and below 0.90 m the "
                "blade keeps its 5 cm width. The top stays at 1.00 m and `blade` stays one closed solid." + KEEP,
      "score": {"watertight": True, "ground": {"tol": 0.002}, "ranges": {"size": [None, [0.998, 1.002], [0.0, 0.08]]},
                "section_max": [{"at": 0.995, "max": 0.01}], "section_min": [{"at": 0.85, "min": 0.048}],
                "nodes": {"blade": {"watertight": True, "components": {"eq": 1}}, "guard": guard}}}]))

# 4 box and lid ----------------------------------------------------------------------------------
box1 = 100 * 60 * 70 - 92 * 56 * 62
boxr = {"watertight": True, "components": {"eq": 1}, "genus": {"eq": 0}, "bbox": {"size": [100, 60, 70], "tol_abs": 0.2},
        "volume": {"value": box1, "tol_rel": 0.01}, "outside_points": [[0, 30, 0]], "inside_points": [[48, 30, 0], [0, 2, 0]]}
lid = lambda hole: {"watertight": True, "bbox": {"size": [100, 5, 70], "tol_abs": 0.2}, "ranges": {"min": [None, [59.9, 60.1], None]},
                    **({"genus": {"eq": 1}, "volume": {"value": round(100 * 70 * 5 - PI * 100 * 5, 1), "tol_rel": 0.01},
                        "outside_points": [[0, 62.5, 0]]} if hole else {"genus": {"eq": 0}, "inside_points": [[0, 62.5, 0]]})}
tasks.append(T("ms_box_lid", "Hollow box with lid", "mm",
    "The scene holds `box`, a solid block 100 mm long (X), 60 mm tall and 70 mm deep (Z), standing on the ground and "
    "centred on the origin horizontally.",
    [{"prompt": "Hollow `box` out from the top: walls 4 mm thick, floor 4 mm thick, open at the top, with the same "
                "outside size (100 x 60 tall x 70 mm). It stays one closed solid named `box`.",
      "score": {"watertight": True, "nodes": {"box": boxr}}},
     {"prompt": "Add a lid named `lid`: a flat plate 100 x 70 mm and 5 mm thick, lying on top of the box (from height "
                "60 to 65 mm) and aligned with it. Keep `box` and `lid` as two separate closed solids." + KEEP,
      "score": {"watertight": True, "components": {"eq": 2}, "nodes": {"box": boxr, "lid": lid(False)}}},
     {"prompt": "Cut a round finger hole of 20 mm diameter straight through the centre of `lid`." + KEEP,
      "score": {"watertight": True, "components": {"eq": 2}, "nodes": {"box": boxr, "lid": lid(True)}}}]))

# 5 house ----------------------------------------------------------------------------------------
w0 = 6 * 3 * 5 - 5.6 * 2.8 * 4.6
win = ([[1.5, 1.5, 2.4], [-1.5, 1.5, 2.4], [1.5, 1.5, -2.4], [-1.5, 1.5, -2.4]])
walls = lambda g, v, pts, s=1.0: {"watertight": True, "components": {"eq": 1}, "genus": {"eq": g},
                                  "bbox": {"size": [6 * s, 3 * s, 5 * s], "tol_abs": 0.01 * s},
                                  "volume": {"value": round(v * s ** 3, 4), "tol_rel": 0.01},
                                  "outside_points": [[c * s for c in p] for p in pts], "inside_points": [[0, 1.5 * s, 2.4 * s]] if g < 5 else [[2.5 * s, 1.5 * s, 2.4 * s]]}
chim = lambda s=1.0: {"watertight": True, "ranges": {"size": [[0.59 * s, 0.61 * s], None, [0.59 * s, 0.61 * s]],
                                                    "max": [None, [5.49 * s, 5.51 * s], None], "min": [None, [3.0 * s, 4.26 * s], None],
                                                    "center": [[1.49 * s, 1.51 * s], None, [-1.01 * s, -0.99 * s]]}}
tasks.append(T("ms_house", "House edits", "m",
    "The scene holds a small house standing on the ground, centred on the origin: `walls`, one closed solid 6 m wide "
    "(X), 5 m deep (Z) and 3 m tall, 0.2 m thick with a 0.2 m floor and open at the top; and `roof`, a gable roof "
    "6.4 x 5.4 m from height 3 m up to a ridge at 5 m running along X. The front wall is at +Z (z = 2.3 to 2.5 m).",
    [{"prompt": "Cut 4 square window openings, 1.0 x 1.0 m, straight through the walls: two in the front wall (+Z) and "
                "two in the back wall (-Z), centred at x = -1.5 m and x = +1.5 m, each spanning heights 1.0-2.0 m. "
                "`walls` stays one closed solid." + KEEP,
      "score": {"watertight": True, "nodes": {"walls": walls(4, w0 - 0.8, win), "roof": {"watertight": True}}}},
     {"prompt": "Cut a door opening 1.0 m wide through the front wall, centred at x = 0, from the top of the floor "
                "(height 0.2 m) up to 2.2 m. Then add a chimney named `chimney`: a closed box 0.6 x 0.6 m in plan, "
                "centred at x = 1.5 m, z = -1.0 m, standing on the roof (its bottom at or below the roof surface there, "
                "which is at about 4.26 m) with its top at 5.5 m." + KEEP,
      "score": {"watertight": True, "nodes": {"walls": walls(5, w0 - 1.2, win + [[0, 1.0, 2.4]]), "roof": {"watertight": True}, "chimney": chim()}}},
     {"prompt": "Scale the whole house up by 1.5 about the origin (x = 0, y = 0, z = 0), so it is 1.5 times bigger in "
                "every direction and still stands on the ground." + KEEP,
      "score": {"watertight": True, "ground": {"tol": 0.005}, "bbox": {"size": [9.6, 8.25, 8.1], "tol_abs": 0.02},
                "nodes": {"walls": walls(5, w0 - 1.2, win + [[0, 1.0, 2.4]], 1.5), "roof": {"watertight": True}, "chimney": chim(1.5)}}}]))

# 6 table ----------------------------------------------------------------------------------------
legs = {f"leg_{k}": {"watertight": True, "ranges": {"size": [None, [0.597, 0.603], None], "min": [None, [-0.002, 0.002], None]}} for k in range(1, 5)}
top65 = {"watertight": True, "bbox": {"size": [1.6, 0.05, 0.9], "tol_abs": 0.003}, "ranges": {"max": [None, [0.648, 0.652], None]}}
top_round = {**top65, "outside_points": [[0.795, 0.625, 0.445], [-0.795, 0.625, -0.445], [0.795, 0.625, -0.445], [-0.795, 0.625, 0.445]],
             "inside_points": [[0.79, 0.625, 0.3], [0.7, 0.625, 0.44], [-0.79, 0.625, -0.3]]}
tasks.append(T("ms_table", "Table edits", "m",
    "The scene holds a dining table: `top`, a board 1.6 m (X) x 0.9 m (Z), 5 cm thick, with its top surface at 0.75 m; "
    "and four legs `leg_1` to `leg_4`, each 7 x 7 cm and 0.70 m tall, standing on the ground near the corners.",
    [{"prompt": "Lower the table: its top surface goes from 0.75 m down to 0.65 m. Shorten the four legs to 0.60 m (still "
                "standing on the ground and meeting the top) and move `top` down 0.1 m." + KEEP,
      "score": {"watertight": True, "ground": {"tol": 0.002}, "ranges": {"size": [None, [0.648, 0.652], None]},
                "nodes": {"top": top65, **legs}}},
     {"prompt": "Round the four vertical corner edges of `top` with a 5 cm radius, so seen from above it is a rectangle "
                "with rounded corners; it stays 1.6 x 0.9 m overall and 5 cm thick." + KEEP,
      "score": {"watertight": True, "nodes": {"top": top_round, **legs}}},
     {"prompt": "Add a lower shelf named `shelf` between the legs: a closed board 1.3 m long (X), 0.7 m deep (Z) and "
                "3 cm thick, centred under the top, with its top surface at 0.15 m." + KEEP,
      "score": {"watertight": True, "nodes": {"top": top_round, **legs, "shelf": {"watertight": True,
                "bbox": {"size": [1.3, 0.03, 0.7], "tol_abs": 0.003},
                "ranges": {"max": [None, [0.148, 0.152], None], "center": [[-0.003, 0.003], None, [-0.003, 0.003]]}}}}}]))

# 7 pipe -----------------------------------------------------------------------------------------
L = 140 + PI / 2 * 60 + (300 - 80)
pipe_bent = {"watertight": True, "components": {"eq": 1}, "genus": {"eq": 1},
             "ranges": {"min": [[-0.5, 0.5], [-0.5, 0.5], [-20.5, -19.5]], "max": [[219.5, 220.5], [299.5, 300.5], [19.5, 20.5]]},
             "volume": {"value": round(PI * (20 ** 2 - 15 ** 2) * L, 1), "tol_rel": 0.03},
             "outside_points": [[200, 250, 0], [100, 20, 0], [100, 250, 0]], "inside_points": [[100, 37.5, 0], [200, 250, 17.5]],
             "section_max": [{"at": 200, "max": 40.5}]}
tasks.append(T("ms_pipe", "Bend a pipe", "mm",
    "The scene holds `pipe`, a straight round tube 40 mm outside and 30 mm inside diameter, open at both ends, lying "
    "along X from x = 0 to x = 300 mm with its axis at height 20 mm and z = 0 (it rests on the ground).",
    [{"prompt": "Bend the pipe into an L: keep the end at x = 0 where it is; the axis runs straight along +X to "
                "x = 140 mm, turns upward through a 90-degree bend of 60 mm centreline radius (centre of the bend at "
                "x = 140, height 80 mm), then runs straight up to height 300 mm, ending in an opening facing up centred "
                "at x = 200 mm, z = 0. Same 40 / 30 mm diameters, open bore all the way, one closed solid named `pipe`.",
      "score": {"watertight": True, "nodes": {"pipe": pipe_bent}}},
     {"prompt": "Add a round flange as a separate object named `flange` at the top end: 90 mm diameter and 10 mm thick, "
                "its top flush with the pipe's top opening (height 300 mm), centred on the pipe axis (x = 200 mm, z = 0), "
                "with a 30 mm bore through it so the pipe stays open." + KEEP,
      "score": {"watertight": True, "nodes": {"pipe": pipe_bent, "flange": {"watertight": True,
                "bbox": {"size": [90, 10, 90], "tol_abs": 1.0},
                "ranges": {"max": [None, [299.5, 300.5], None], "center": [[199.5, 200.5], None, [-0.5, 0.5]]},
                "outside_points": [[200, 295, 0]], "inside_points": [[235, 295, 0]]}}}}]))

# 8 robot arm (re-rig) ---------------------------------------------------------------------------
claw = {"watertight": True, "bbox": {"size": [0.20, 0.15, 0.10], "tol_abs": 0.002},
        "ranges": {"min": [None, [0.998, 1.002], None], "center": [[-0.002, 0.002], None, [-0.002, 0.002]]}}
tasks.append(T("ms_robot_arm", "Robot arm: add a part and re-rig", "m",
    "The scene holds a toy robot arm: `arm`, a square column 0.1 x 0.1 m, 1.0 m tall, standing on the ground on the "
    "vertical axis, skinned to a skeleton with two joints: `base` at the ground (it moves the lower half) and its "
    "child `fore` at height 0.5 m (it moves the upper half). In Blender the skeleton is an armature object; in "
    "meshforge it is the skin carried by the file.",
    [{"prompt": "Add a claw named `claw` on top of the arm: a closed box 0.20 m wide (X), 0.15 m tall and 0.10 m deep "
                "(Z), centred on the arm's axis, spanning heights 1.00-1.15 m." + KEEP,
      "score": {"watertight": True, "nodes": {"claw": claw, "arm": {"watertight": True, "bbox": {"size": [0.1, 1.0, 0.1], "tol_abs": 0.002}}}}},
     {"prompt": "Re-rig the model: skin every mesh (the arm and the claw) to the same two-joint skeleton (`base`, "
                "`fore`, unchanged) with automatic weights. Every vertex must have skin weights that sum to 1; the "
                "lower part (below 0.35 m) must follow `base` and the upper part (above 0.65 m, the claw included) "
                "must follow `fore` (checked: in each of those regions at least 90% of the vertices have that joint as "
                "their largest weight; each vertex's weights sum to 1 within 0.01). The claw may stay a separate object or be joined into the arm; if joined, the "
                "result keeps the name `arm`.",
      "score": {"watertight": True, "bbox": {"size": [0.2, 1.15, 0.1], "tol_abs": 0.002},
                "skin": {"joints": ["base", "fore"], "sum_tol": 0.01,
                         "regions": [{"axis": 1, "lt": 0.35, "bone": "base", "share": 0.9},
                                     {"axis": 1, "gt": 0.65, "bone": "fore", "share": 0.9},
                                     {"axis": 1, "gt": 1.001, "bone": "fore", "share": 0.9}]}}}]))

# 9 chair ----------------------------------------------------------------------------------------
arm = lambda x: {"watertight": True, "bbox": {"size": [0.05, 0.04, 0.40], "tol_abs": 0.003},
                 "ranges": {"max": [None, [0.668, 0.672], None], "center": [[x - 0.005, x + 0.005], None, [-0.03, 0.03]]}}
post = lambda x: {"watertight": True, "ranges": {"min": [None, [0.40, 0.475], None], "max": [None, [0.62, 0.672], None],
                                                 "center": [[x - 0.03, x + 0.03], None, None]}}
tasks.append(T("ms_chair", "Chair: armrests and a taller back", "m",
    "The scene holds a chair: `seat`, a board 0.45 x 0.45 m and 5 cm thick with its top at 0.47 m, centred on the "
    "origin; four legs `leg_1` to `leg_4` (4 x 4 cm, 0.42 m tall) at x, z = +-0.2 m; and `backrest`, a board 0.45 m "
    "wide and 3 cm thick along the back edge (z = -0.225 to -0.195 m) from 0.47 to 0.90 m.",
    [{"prompt": "Add two armrests named `arm_left` and `arm_right`: each a closed box 0.05 m wide (X), 0.04 m thick "
                "(Y) and 0.40 m long front to back (Z), centred front to back over the seat, along the left "
                "(x = -0.2 m) and right (x = +0.2 m) edges, with their tops at 0.67 m. Support each with a post named "
                "`post_left` / `post_right` (any closed solid) standing on the seat near its armrest's centre and "
                "reaching up to the armrest." + KEEP,
      "score": {"watertight": True, "nodes": {"arm_left": arm(-0.2), "arm_right": arm(0.2), "post_left": post(-0.2), "post_right": post(0.2),
                                              "backrest": {"ranges": {"max": [None, [0.898, 0.902], None]}}}}},
     {"prompt": "Make the backrest 0.2 m taller: its top goes from 0.90 m to 1.10 m, with the same width, thickness and "
                "bottom." + KEEP,
      "score": {"watertight": True, "ground": {"tol": 0.002}, "ranges": {"size": [None, [1.098, 1.102], None]},
                "nodes": {"arm_left": arm(-0.2), "arm_right": arm(0.2), "backrest": {"watertight": True,
                          "bbox": {"size": [0.45, 0.63, 0.03], "tol_abs": 0.003}, "ranges": {"min": [None, [0.468, 0.472], None]}}}}}]))

# 10 fence ---------------------------------------------------------------------------------------
tasks.append(T("ms_fence", "Fence: extend and thin out", "m",
    "The scene holds a fence section: posts `post_1` (x = 0) and `post_2` (x = 2.0 m), each 0.1 x 0.1 m and 1.2 m "
    "tall; two rails `rail_1` and `rail_2` (x from -0.05 to 2.05 m, 8 cm tall, at heights 0.26-0.34 and 0.86-0.94 m, "
    "z = 0.05-0.09 m); and 9 pickets `picket_1` to `picket_9`, each 8 cm wide (X), 1.0 m tall (heights 0.05-1.05 m) "
    "and 2 cm thick (z = 0.09-0.11 m), centred at x = 0.2, 0.4, ..., 1.8 m. Every part is a separate closed solid.",
    [{"prompt": "Extend the fence to 4 m: add a post named `post_3` at x = 4.0 m, the same as the others; lengthen both "
                "rails so they run from x = -0.05 to 4.05 m; and continue the pickets with the same size, height and "
                "0.2 m spacing at x = 2.2, 2.4, ..., 3.8 m (named `picket_10` to `picket_18`). Keep every part a "
                "separate closed solid (no unions)." + KEEP,
      "score": {"watertight": True, "components": {"eq": 23}, "bbox": {"size": [4.1, 1.2, 0.16], "tol_abs": 0.005},
                "nodes": {"post_3": {"ranges": {"center": [[3.995, 4.005], [0.598, 0.602], None]}},
                          "rail_1": {"bbox": {"size": [4.1, 0.08, 0.04], "tol_abs": 0.003}},
                          "rail_2": {"bbox": {"size": [4.1, 0.08, 0.04], "tol_abs": 0.003}},
                          "picket_18": {"ranges": {"center": [[3.795, 3.805], [0.548, 0.552], None]}}},
                "inside_points": [[3.0, 0.6, 0.1]]}},
     {"prompt": "Thin out the pickets: delete every second picket (`picket_2`, `picket_4`, ..., `picket_18`), leaving "
                "9 pickets 0.4 m apart. Nothing else changes." + KEEP,
      "score": {"watertight": True, "components": {"eq": 14}, "bbox": {"size": [4.1, 1.2, 0.16], "tol_abs": 0.005},
                "outside_points": [[0.4, 0.6, 0.1], [3.8, 0.6, 0.1]], "inside_points": [[0.2, 0.6, 0.1], [3.6, 0.6, 0.1]],
                "nodes": {"picket_2": {"absent": True}, "picket_18": {"absent": True}, "picket_17": {"watertight": True}}}}]))

# 11 bracket -------------------------------------------------------------------------------------
Lv = 80 * (60 * 8 + 8 * 52)
v1 = Lv - 2 * PI * 4 ** 2 * 8
v2 = v1 - (32 * 8 + PI * 16) * 8
brk = lambda g, v, outs, ins: {"watertight": True, "components": {"eq": 1}, "genus": {"eq": g},
                               "bbox": {"size": [80, 60, 60], "tol_abs": 0.2}, "volume": {"value": round(v, 1), "tol_rel": 0.01},
                               "outside_points": outs, "inside_points": ins}
holes = [[25, 4, -10], [-25, 4, -10]]
slot = [[0, 40, 26], [18, 40, 26]]
tasks.append(T("ms_bracket", "Bracket: holes, slot, rounded edge", "mm",
    "The scene holds `bracket`, an L-shaped bracket as one closed solid, 80 mm wide along X (x = -40 to 40): a base "
    "plate 8 mm thick on the ground spanning z = -30 to 30 mm, and an upright plate 8 mm thick at the back "
    "(z = 22 to 30 mm) rising to 60 mm.",
    [{"prompt": "Drill two round 8 mm through-holes straight down through the base plate, centred at x = -25 mm and "
                "x = +25 mm, z = -10 mm. `bracket` stays one closed solid.",
      "score": {"watertight": True, "nodes": {"bracket": brk(2, v1, holes, [[0, 4, -10]])}}},
     {"prompt": "Cut a slot through the upright plate (along Z): 40 mm long left-right and 8 mm tall, with rounded "
                "ends (4 mm radius), centred at x = 0, height 40 mm. `bracket` stays one closed solid.",
      "score": {"watertight": True, "nodes": {"bracket": brk(3, v2, holes + slot, [[0, 46, 26], [0, 4, -10]])}}},
     {"prompt": "Round the upright plate's top back edge (the edge along X at height 60 mm, z = 30 mm) with a 4 mm "
                "radius. Nothing else changes; `bracket` stays one closed solid.",
      "score": {"watertight": True, "nodes": {"bracket": {**brk(3, v2 - 80 * (1 - PI / 4) * 16, holes + slot + [[0, 59.6, 29.6], [35, 59.6, 29.6]],
                                                                [[0, 46, 26], [0, 59.5, 27], [0, 59.6, 22.4]]),
                                                         "volume": {"value": round(v2 - 80 * (1 - PI / 4) * 16, 1), "tol_rel": 0.01}}}}}]))

# 12 tavern: a long session (12 steps in one conversation) ------------------------------------
def placed(size, x, z, y0=0.0, parts=None, tol=0.01):
    r = {"watertight": True, "bbox": {"size": size, "tol_abs": tol},
         "ranges": {"center": [[round(x - tol, 4), round(x + tol, 4)], None, [round(z - tol, 4), round(z + tol, 4)]],
                    "min": [None, [round(y0 - 0.003, 4), round(y0 + 0.003, 4)], None]}}
    if parts:
        r["components"] = {"min": parts}
    return r


TABLE, CHAIR, BARREL, CRATE = [1.6, 0.75, 0.9], [0.45, 0.9, 0.5], [0.6, 0.9, 0.6], [0.6, 0.6, 0.6]
CHAIR_T = [0.5, 0.9, 0.45]   # a chair turned a quarter turn
table = lambda x, z, size=TABLE: placed(size, x, z, parts=5)
chair = lambda x, z, size=CHAIR: placed(size, x, z, parts=5)
barrel = lambda x, z, h=0.9: placed([0.6, h, 0.6], x, z, parts=3)
crate = lambda x, z, y0=0.0: placed(CRATE, x, z, y0)
TAV_KEEP = " Keep every other object, its place and its name as they are."
tasks.append(T("ms_tavern", "Tavern scene (long session)", "m",
    "The scene holds `floor`, the tavern's floor: a slab 10 m (X) x 8 m (Z), 0.1 m thick, centred on the origin, its top "
    "surface at y = 0 (the ground). You will furnish the room in several steps. Each piece of furniture is ONE object "
    "with the given name; its parts (top, legs, ...) may be separate closed solids inside that object. \"Standing on "
    "the floor\" means its lowest point is at y = 0. Positions are the (x, z) centre of an object's bounding box.",
    [{"prompt": "Add three rectangular wooden dining tables `table_1`, `table_2` and `table_3`, each with a top and four "
                "legs, 1.6 m (X) x 0.75 m tall x 0.9 m (Z), standing on the floor at (x, z) = (-3, 0), (0, 0) and (3, 0)."
                + TAV_KEEP,
      "score": {"watertight": True, "nodes": {"table_1": table(-3, 0), "table_2": table(0, 0), "table_3": table(3, 0)}}},
     {"prompt": "Add six wooden chairs, two per table, one on each long side: `chair_1` and `chair_2` at (-3, -0.8) and "
                "(-3, 0.8), `chair_3` and `chair_4` at (0, -0.8) and (0, 0.8), `chair_5` and `chair_6` at (3, -0.8) and "
                "(3, 0.8). Each chair has a seat 0.45 m high, four legs and a backrest on the side away from its table, "
                "and is 0.45 m (X) x 0.9 m tall x 0.5 m (Z), standing on the floor." + TAV_KEEP,
      "score": {"watertight": True, "nodes": {f"chair_{k + 1}": chair(x, z) for k, (x, z) in
                enumerate([(-3, -0.8), (-3, 0.8), (0, -0.8), (0, 0.8), (3, -0.8), (3, 0.8)])}}},
     {"prompt": "Add four wooden barrels in the back corner, each 0.6 m across and 0.9 m tall with a bulging middle and "
                "at least two metal hoops (hoops may be separate solids in the barrel object), standing on the floor: "
                "`barrel_1` at (4.2, 3.2), `barrel_2` at (3.4, 3.2), `barrel_3` at (4.2, 2.4), `barrel_4` at (3.4, 2.4)."
                + TAV_KEEP,
      "score": {"watertight": True, "nodes": {"barrel_1": barrel(4.2, 3.2), "barrel_2": barrel(3.4, 3.2),
                                              "barrel_3": barrel(4.2, 2.4), "barrel_4": barrel(3.4, 2.4)}}},
     {"prompt": "Add three wooden crates, each a 0.6 m cube: `crate_1` at (-4.2, -3.2) and `crate_2` at (-3.4, -3.2) "
                "standing on the floor, and `crate_3` stacked on top of `crate_1` (same x, z; its bottom at y = 0.6)."
                + TAV_KEEP,
      "score": {"watertight": True, "nodes": {"crate_1": crate(-4.2, -3.2), "crate_2": crate(-3.4, -3.2),
                                              "crate_3": crate(-4.2, -3.2, 0.6)}}},
     {"prompt": "Move `table_2` and its two chairs (`chair_3`, `chair_4`) 1 m along +X, so they are centred at x = 1."
                + TAV_KEEP,
      "score": {"watertight": True, "nodes": {"table_2": table(1, 0), "chair_3": chair(1, -0.8), "chair_4": chair(1, 0.8),
                                              "table_1": table(-3, 0)}}},
     {"prompt": "Replace `table_3` with a round table of the same name: a round top 1.2 m across, 0.75 m tall, with legs, "
                "standing on the floor at (3, 0)." + TAV_KEEP,
      "score": {"watertight": True, "nodes": {"table_3": placed([1.2, 0.75, 1.2], 3, 0, parts=2),
                                              "chair_5": chair(3, -0.8), "chair_6": chair(3, 0.8)}}},
     {"prompt": "Turn `chair_1` and `chair_2` a quarter turn (90 degrees) about the vertical axis, each in place (same "
                "centre), so each is now 0.5 m along X and 0.45 m along Z." + TAV_KEEP,
      "score": {"watertight": True, "nodes": {"chair_1": chair(-3, -0.8, CHAIR_T), "chair_2": chair(-3, 0.8, CHAIR_T)}}},
     {"prompt": "Make all four barrels 1.1 m tall (still 0.6 m across), still standing on the floor at the same places."
                + TAV_KEEP,
      "score": {"watertight": True, "nodes": {"barrel_1": barrel(4.2, 3.2, 1.1), "barrel_2": barrel(3.4, 3.2, 1.1),
                                              "barrel_3": barrel(4.2, 2.4, 1.1), "barrel_4": barrel(3.4, 2.4, 1.1)}}},
     {"prompt": "Remove `chair_6` and `crate_2` from the scene." + TAV_KEEP,
      "score": {"watertight": True, "nodes": {"chair_6": {"absent": True}, "crate_2": {"absent": True},
                                              "crate_3": crate(-4.2, -3.2, 0.6), "chair_5": chair(3, -0.8)}}},
     {"prompt": "Add a fourth table `table_4` like the original `table_1` (1.6 m x 0.75 m x 0.9 m, top and four legs) at "
                "(-3, 2.6), with two chairs like the original chairs (0.45 m along X, 0.5 m along Z, backrest away from "
                "the table): `chair_7` at (-3, 1.8) and `chair_8` at (-3, 3.4)." + TAV_KEEP,
      "score": {"watertight": True, "nodes": {"table_4": table(-3, 2.6), "chair_7": chair(-3, 1.8), "chair_8": chair(-3, 3.4)}}},
     {"prompt": "Make `table_1` taller: 0.85 m tall instead of 0.75 m, its top still 1.6 m x 0.9 m, still standing on the "
                "floor at (-3, 0)." + TAV_KEEP,
      "score": {"watertight": True, "nodes": {"table_1": table(-3, 0, [1.6, 0.85, 0.9]), "table_4": table(-3, 2.6)}}},
     {"prompt": "Add a small house `house` behind the tavern, as one object: walls, a pitched roof, a door, at least two "
                "windows and a chimney, 6 m (X) x 5.5 m tall (to the top of the chimney) x 5 m (Z), standing on the ground "
                "at (0, -9)." + TAV_KEEP,
      "score": {"watertight": True, "nodes": {"house": placed([6.0, 5.5, 5.0], 0, -9, parts=5, tol=0.05)}}}]))

for t in tasks:
    for st in t["steps"]:   # every checked rule, in words (generated from the score, so no hidden limits)
        st["prompt"] = st["prompt"].rstrip() + " " + checked_limits(st["score"], t["units"])
    with open(os.path.join(HERE, t["id"] + ".json"), "w") as f:
        json.dump(t, f, indent=1)
print(len(tasks), "tasks,", sum(len(t["steps"]) for t in tasks), "steps")
