#!/usr/bin/env python3
"""Quick blind check sheets (grip loop): hlab plus several candidates, council views.

Each candidate has its own w5_render_dump folder (column A = hlab's weights,
B = the candidate). Per dump file present in every folder, one sheet: hlab's
panel and each candidate's B panel (overview + the council close-ups),
shuffled, numbered 1..n. The key goes to a separate file.

  python3 scripts/grip_quick.py OUT_DIR KEY_JSON SEED LABEL=DUMP_DIR [LABEL=DUMP_DIR ...]

Same clothing guard as w5_render.py: a dump without the base layer is refused.
Inputs and outputs are hlab data: bench-results/local/ only, never committed.
"""
import json
import os
import random
import sys

import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import w5_render as wr  # noqa: E402

DIGITS = {
    "1": ["00100", "01100", "00100", "00100", "00100", "00100", "01110"],
    "2": ["01110", "10001", "00001", "00010", "00100", "01000", "11111"],
    "3": ["11110", "00001", "00001", "01110", "00001", "00001", "11110"],
    "4": ["00010", "00110", "01010", "10010", "11111", "00010", "00010"],
    "5": ["11111", "10000", "11110", "00001", "00001", "10001", "01110"],
    "6": ["00110", "01000", "10000", "11110", "10001", "10001", "01110"],
    "7": ["11111", "00001", "00010", "00100", "01000", "01000", "01000"],
    "8": ["01110", "10001", "10001", "01110", "10001", "10001", "01110"],
    "9": ["01110", "10001", "10001", "01111", "00001", "00010", "01100"],
}
wr.FONT.update(DIGITS)


def panel(meta, pc, tris, part, fn):
    lo, hi = pc.min(0), pc.max(0)
    views = [wr.render(pc, tris, part, (lo + hi) / 2, meta["views"][0], 0.55 * (hi - lo).max())]
    if wr.LAST_BASE_PIXELS == 0:
        sys.exit(f"REFUSED {fn}: base layer not visible in the overview")
    for v in meta["views"]:
        views.append(wr.render(pc, tris, part, meta["center"], v, meta["half"]))
    return np.concatenate(views, axis=0)


def main():
    out_dir, key_path, seed = sys.argv[1], sys.argv[2], int(sys.argv[3])
    cands = [a.split("=", 1) for a in sys.argv[4:]]
    rng = random.Random(seed)
    os.makedirs(out_dir, exist_ok=True)
    files = sorted(f for f in os.listdir(cands[0][1]) if f.endswith(".bin"))
    key = {}
    for k, fn in enumerate(files):
        cols = []
        meta0 = None
        for ci, (label, d) in enumerate(cands):
            p = os.path.join(d, fn)
            if not os.path.exists(p):
                continue
            meta, c, tris, part = wr.read_dump(p)
            if not (part == 1).any() or not (part == 0).any():
                sys.exit(f"REFUSED {fn}: dump lacks the base layer (or the body)")
            if meta0 is None:
                meta0 = meta
                cols.append(("hlab", panel(meta, c["A"], tris, part, fn)))
            cols.append((label, panel(meta, c["B"], tris, part, fn)))
        rng.shuffle(cols)
        sep = np.full((cols[0][1].shape[0], 8, 3), 0.6)
        parts, case = [], f"sheet{k + 1:02d}"
        key[case] = {"source": fn, "hero": meta0["hero"], "tier": meta0["tier"], "clip": meta0["clip"]}
        for n, (label, img) in enumerate(cols, 1):
            img = img.copy()
            wr.label(img, str(n), 12, 12)
            parts += [img, sep]
            key[case][str(n)] = label
        wr.write_png(os.path.join(out_dir, f"{case}.png"), np.concatenate(parts[:-1], axis=1))
    with open(key_path, "w") as f:
        json.dump(key, f, indent=1)
    print(f"{len(files)} sheets in {out_dir}")


if __name__ == "__main__":
    main()
