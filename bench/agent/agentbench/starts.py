# SPDX-License-Identifier: MIT OR Apache-2.0
"""Starting models of the multi-step (edit) tasks, built deterministically in pure Python
(agentbench/shapes.py, agentbench/glb.py), so both surfaces load the very same .glb file.
Synthetic shapes only. Y is up.

  python3 -m agentbench.starts OUT_DIR      writes OUT_DIR/<task>.glb and prints their sha256
"""
from __future__ import annotations

import hashlib
import math
import os
import sys

from . import glb, shapes as S


def _n(name, mesh, weights=None):
    return {"name": name, "mesh": mesh, "weights": weights}


def mug():
    return [_n("body", S.cup(0.04, 0.10, 0.005, 0.006, seg=48)),
            _n("handle", S.torus_xy(0.052, 0.05, 0.0, 0.022, 0.006, seg=32, tube=12))], None


def cabinet():
    return [_n("cabinet", S.box_minmax((-0.3, 0.0, -0.2), (0.3, 0.8, 0.2)))], None


def sword():
    return [_n("blade", S.box_minmax((-0.025, 0.20, -0.004), (0.025, 0.80, 0.004))),
            _n("grip", S.cylinder(0.0, 0.05, 0.0, 0.015, 0.15, seg=24)),
            _n("pommel", S.sphere(0.0, 0.03, 0.0, 0.03, seg=24, rings=12))], None


def box_lid():
    return [_n("box", S.box_minmax((-50, 0, -35), (50, 60, 35)))], None


def house():
    return [_n("walls", S.open_box((-3.0, 0.0, -2.5), (3.0, 3.0, 2.5), 0.2, 0.2)),
            _n("roof", S.prism_roof(-3.2, 3.2, 3.0, 5.0, -2.7, 2.7))], None


def table():
    nodes = [_n("top", S.box_minmax((-0.8, 0.70, -0.45), (0.8, 0.75, 0.45)))]
    for k, (x, z) in enumerate([(-0.72, -0.37), (0.72, -0.37), (-0.72, 0.37), (0.72, 0.37)], 1):
        nodes.append(_n(f"leg_{k}", S.box(x, 0.35, z, 0.07, 0.70, 0.07)))
    return nodes, None


def pipe():
    return [_n("pipe", S.tube_path([(0.0, 20.0, 0.0), (300.0, 20.0, 0.0)], 20.0, 15.0, seg=48))], None


def robot_arm():
    mesh = S.square_column(0.0, 0.0, 0.1, 0.0, 1.0, 10)
    weights = []
    for x, y, z in mesh[0]:
        if y < 0.5 - 1e-9:
            weights.append(((0, 1, 0, 0), (1.0, 0.0, 0.0, 0.0)))
        elif y > 0.5 + 1e-9:
            weights.append(((1, 0, 0, 0), (1.0, 0.0, 0.0, 0.0)))
        else:
            weights.append(((0, 1, 0, 0), (0.5, 0.5, 0.0, 0.0)))
    skin = {"joints": [("base", [0.0, 0.0, 0.0], None), ("fore", [0.0, 0.5, 0.0], 0)]}
    return [_n("arm", mesh, weights)], skin


def chair():
    nodes = [_n("seat", S.box_minmax((-0.225, 0.42, -0.225), (0.225, 0.47, 0.225)))]
    for k, (x, z) in enumerate([(-0.2, -0.2), (0.2, -0.2), (-0.2, 0.2), (0.2, 0.2)], 1):
        nodes.append(_n(f"leg_{k}", S.box(x, 0.21, z, 0.04, 0.42, 0.04)))
    nodes.append(_n("backrest", S.box_minmax((-0.225, 0.47, -0.225), (0.225, 0.90, -0.195))))
    return nodes, None


def fence():
    nodes = [_n("post_1", S.box(0.0, 0.6, 0.0, 0.1, 1.2, 0.1)), _n("post_2", S.box(2.0, 0.6, 0.0, 0.1, 1.2, 0.1)),
             _n("rail_1", S.box_minmax((-0.05, 0.26, 0.05), (2.05, 0.34, 0.09))),
             _n("rail_2", S.box_minmax((-0.05, 0.86, 0.05), (2.05, 0.94, 0.09)))]
    for k in range(1, 10):
        nodes.append(_n(f"picket_{k}", S.box_minmax((0.2 * k - 0.04, 0.05, 0.09), (0.2 * k + 0.04, 1.05, 0.11))))
    return nodes, None


def bracket():
    prof = [(-30, 0), (30, 0), (30, 60), (22, 60), (22, 8), (-30, 8)]
    return [_n("bracket", S.extrude_x(prof, -40, 40, fan_from=4))], None


def tavern():
    return [_n("floor", S.box_minmax((-5.0, -0.1, -4.0), (5.0, 0.0, 4.0)))], None


STARTS = {"ms_tavern": tavern, "ms_mug": mug, "ms_cabinet": cabinet, "ms_sword": sword, "ms_box_lid": box_lid, "ms_house": house,
          "ms_table": table, "ms_pipe": pipe, "ms_robot_arm": robot_arm, "ms_chair": chair, "ms_fence": fence,
          "ms_bracket": bracket}


def write_start(task_id, path):
    nodes, skin = STARTS[task_id]()
    glb.write_scene(path, nodes, skin)
    return hashlib.sha256(open(path, "rb").read()).hexdigest()


if __name__ == "__main__":
    out = sys.argv[1]
    os.makedirs(out, exist_ok=True)
    for tid in STARTS:
        print(tid, write_start(tid, os.path.join(out, f"{tid}.glb")))
