#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Print the prompt for one blind judge of one anonymous asset folder.

usage: judge_prompt.py JDIR/<id>
The judge sees only the request, the rubric and the pictures in that folder: no tool name,
no agent reasoning, no other folder.
"""
import pathlib, sys

HERE = pathlib.Path(__file__).resolve().parent
d = pathlib.Path(sys.argv[1]).resolve()
req = (d / "request.txt").read_text().strip()
rubric = (HERE / "rubric.md").read_text().split("\n", 1)[1].strip()
pics = "\n".join(f"- {d / n}: {w}" for n, w in [
    ("sheet.png", "front, side, top and 3/4 views"), ("hero.png", "a large 3/4 view"),
    ("distance.png", "3/4 and front at game distance (small)"), ("wire.png", "3/4 view with the polygon edges"),
    ("pose.png", "the rigged asset bent into a pose by its skeleton (the other pictures show the rest pose)")]
    if (d / n).exists())
n_pics = len(pics.splitlines())
print(f"""You are one judge on a blind panel scoring a 3D game asset. Look only at the {n_pics} pictures listed
below, with the Read tool ({n_pics} Read calls, nothing else). Do not open, list or search any other file or
folder, and use no other tool.

## The request the asset was made for

{req}

## Pictures

{pics}

## Rubric

{rubric}

## Your answer

Reply with exactly one line of JSON and nothing else:
{{"score": <1-10 integer>, "request": <1-10>, "distance": <1-10>, "clean": <1-10>, "proportions": <1-10>, "budget": <1-10>, "critique": "<one sentence: the most important thing to fix>"}}
""")
