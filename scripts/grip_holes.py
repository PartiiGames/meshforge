#!/usr/bin/env python3
"""Silhouette holes in the council close-ups (grip loop).

Council 8's plain-grip complaints were holes and slits between the curled
fingers and the palm, seen in the underside view. This measures them in
the same views the judges see: per dump and close-up view, the background
pixels that the posed mesh encloses (not connected to the frame border),
for column A (hlab) and B (the candidate).

  python3 scripts/grip_holes.py LABEL=DUMP_DIR [LABEL=DUMP_DIR ...]

Prints one row per dump file: hole pixels per view for hlab and each
candidate, and the sum. Numbers only; nothing is written.
"""
import os
import sys

import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import w5_render as wr  # noqa: E402


def holes(img):
    bg = np.all(np.abs(img - wr.BG) < 1e-9, axis=2)
    reach = np.zeros_like(bg)
    reach[0, :], reach[-1, :], reach[:, 0], reach[:, -1] = bg[0, :], bg[-1, :], bg[:, 0], bg[:, -1]
    while True:
        grow = reach.copy()
        grow[1:, :] |= reach[:-1, :]
        grow[:-1, :] |= reach[1:, :]
        grow[:, 1:] |= reach[:, :-1]
        grow[:, :-1] |= reach[:, 1:]
        grow &= bg
        if (grow == reach).all():
            break
        reach = grow
    return int((bg & ~reach).sum())


def main():
    cands = [a.split("=", 1) for a in sys.argv[1:]]
    files = sorted(f for f in os.listdir(cands[0][1]) if f.endswith(".bin"))
    tot = {}
    for fn in files:
        row = []
        for ci, (label, d) in enumerate(cands):
            p = os.path.join(d, fn)
            if not os.path.exists(p):
                continue
            meta, cols, tris, part = wr.read_dump(p)
            keys = (["hlab"] if ci == 0 else []) + [label]
            srcs = (["A"] if ci == 0 else []) + ["B"]
            for k, c in zip(keys, srcs):
                hs = [holes(wr.render(cols[c], tris, part, meta["center"], v, meta["half"])) for v in meta["views"]]
                row.append(f"{k} {'/'.join(map(str, hs))}={sum(hs)}")
                tot[k] = tot.get(k, 0) + sum(hs)
        print(f"{fn[:-4]:<34} " + "  ".join(row))
    print("total " + "  ".join(f"{k}={v}" for k, v in tot.items()))


if __name__ == "__main__":
    main()
