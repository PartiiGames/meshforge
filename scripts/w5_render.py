#!/usr/bin/env python3
"""W5 bend-test renders for the blind council (design §6.5).

A tiny CPU z-buffer rasteriser (numpy only, BSD) over the posed meshes that
`cargo test --release --features gltf --test w5_diag w5_render_dump -- --ignored`
dumps to bench-results/local/w5/dump/. For each case it draws column A
(hlab's weights) and column B (meshforge) side by side under random labels,
and writes the label key to a separate file.

Owner's clothing rule, enforced here: a dump is the WHOLE fused primitive
(skin plus the base layer: jeans, and the sweatshirt on hero-woman). The
script refuses to render (exit 2) a dump without base-layer triangles, and
it always draws every triangle; it never draws or writes the skin alone.

Usage: python3 scripts/w5_render.py [dump_dir] [out_dir] [seed] [key_path]
Images and the key are local results (bench-results/local/ is git-ignored);
the inputs are all-rights-reserved and must never be committed.
"""
import json
import os
import random
import struct
import sys
import zlib

import numpy as np

W, H = 520, 620  # one panel
LAST_BASE_PIXELS = 0
SKIN = np.array([0.80, 0.66, 0.56])
BASE = np.array([0.36, 0.43, 0.56])
BG = np.array([0.95, 0.95, 0.95])


def read_dump(path):
    with open(path, "rb") as f:
        n = struct.unpack("<I", f.read(4))[0]
        meta = json.loads(f.read(n))
        nv, nt = meta["vertices"], meta["triangles"]
        cols = {}
        for c in meta["columns"]:
            cols[c] = np.frombuffer(f.read(12 * nv), dtype="<f4").reshape(nv, 3).astype(np.float64)
        tris = np.frombuffer(f.read(12 * nt), dtype="<u4").reshape(nt, 3).astype(np.int64)
        part = np.frombuffer(f.read(nt), dtype="u1")
    return meta, cols, tris, part


def look_basis(view):
    f = np.asarray(view, float)
    f /= np.linalg.norm(f)
    up = np.array([0.0, 1.0, 0.0])
    if abs(f @ up) > 0.95:
        up = np.array([0.0, 0.0, -1.0])
    r = np.cross(f, up)
    r /= np.linalg.norm(r)
    u = np.cross(r, f)
    return r, u, f


def render(pos, tris, part, center, view, half):
    """Orthographic, camera looking along `view` at `center`, `half` = half
    height of the frame in metres. Flat Lambert shading, headlight."""
    r, u, f = look_basis(view)
    rel = pos - np.asarray(center)
    x = rel @ r
    y = rel @ u
    z = rel @ f  # depth, larger = farther
    s = (H / 2) / half
    px = W / 2 + x * s
    py = H / 2 - y * s
    img = np.tile(BG, (H, W, 1))
    zbuf = np.full((H, W), np.inf)
    idx = np.full((H, W), 255, dtype=np.uint8)
    a, b, c = pos[tris[:, 0]], pos[tris[:, 1]], pos[tris[:, 2]]
    n = np.cross(b - a, c - a)
    nl = np.linalg.norm(n, axis=1)
    nl[nl == 0] = 1
    n /= nl[:, None]
    shade = np.abs(n @ f)  # two-sided
    col = np.where(part[:, None] == 0, SKIN, BASE)
    global LAST_BASE_PIXELS
    col = col * (0.25 + 0.75 * shade[:, None])
    # Only triangles that reach the frame are rasterised (the close-ups
    # show a small part of the body; nothing is removed from the mesh).
    tx, ty = px[tris], py[tris]
    vis = (tx.max(1) >= 0) & (tx.min(1) < W) & (ty.max(1) >= 0) & (ty.min(1) < H)
    for t in np.nonzero(vis)[0]:
        i0, i1, i2 = tris[t]
        xs = np.array([px[i0], px[i1], px[i2]])
        ys = np.array([py[i0], py[i1], py[i2]])
        x0, x1 = max(int(np.floor(xs.min())), 0), min(int(np.ceil(xs.max())), W - 1)
        y0, y1 = max(int(np.floor(ys.min())), 0), min(int(np.ceil(ys.max())), H - 1)
        if x0 > x1 or y0 > y1:
            continue
        den = (ys[1] - ys[2]) * (xs[0] - xs[2]) + (xs[2] - xs[1]) * (ys[0] - ys[2])
        if abs(den) < 1e-12:
            continue
        gx, gy = np.meshgrid(np.arange(x0, x1 + 1) + 0.5, np.arange(y0, y1 + 1) + 0.5)
        l0 = ((ys[1] - ys[2]) * (gx - xs[2]) + (xs[2] - xs[1]) * (gy - ys[2])) / den
        l1 = ((ys[2] - ys[0]) * (gx - xs[2]) + (xs[0] - xs[2]) * (gy - ys[2])) / den
        l2 = 1 - l0 - l1
        m = (l0 >= 0) & (l1 >= 0) & (l2 >= 0)
        if not m.any():
            continue
        zz = l0 * z[i0] + l1 * z[i1] + l2 * z[i2]
        sub = zbuf[y0:y1 + 1, x0:x1 + 1]
        m &= zz < sub
        sub[m] = zz[m]
        img[y0:y1 + 1, x0:x1 + 1][m] = col[t]
        idx[y0:y1 + 1, x0:x1 + 1][m] = part[t]
    LAST_BASE_PIXELS = int((idx == 1).sum())
    return img


FONT = {  # 5x7 glyphs for the labels
    "A": ["01110", "10001", "10001", "11111", "10001", "10001", "10001"],
    "B": ["11110", "10001", "10001", "11110", "10001", "10001", "11110"],
    "P": ["11110", "10001", "10001", "11110", "10000", "10000", "10000"],
    "Q": ["01110", "10001", "10001", "10001", "10101", "10010", "01101"],
    "X": ["10001", "10001", "01010", "00100", "01010", "10001", "10001"],
    "Y": ["10001", "10001", "01010", "00100", "00100", "00100", "00100"],
}


def label(img, ch, x, y, scale=6):
    for r, row in enumerate(FONT[ch]):
        for c, bit in enumerate(row):
            if bit == "1":
                img[y + r * scale:y + (r + 1) * scale, x + c * scale:x + (c + 1) * scale] = 0.1


def write_png(path, img):
    a = (np.clip(img, 0, 1) * 255).astype(np.uint8)
    h, w, _ = a.shape
    raw = b"".join(b"\x00" + a[i].tobytes() for i in range(h))

    def chunk(t, d):
        c = struct.pack(">I", len(d)) + t + d
        return c + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)

    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")
    with open(path, "wb") as f:
        f.write(png)


def main():
    root = os.path.join(os.path.dirname(__file__), "..", "bench-results", "local", "w5")
    dump_dir = sys.argv[1] if len(sys.argv) > 1 else os.path.join(root, "dump")
    out_dir = sys.argv[2] if len(sys.argv) > 2 else os.path.join(root, "council")
    seed = int(sys.argv[3]) if len(sys.argv) > 3 else 20261127
    rng = random.Random(seed)
    os.makedirs(out_dir, exist_ok=True)
    key = {}
    files = sorted(f for f in os.listdir(dump_dir) if f.endswith(".bin"))
    if not files:
        sys.exit("no dumps found")
    for k, fn in enumerate(files):
        meta, cols, tris, part = read_dump(os.path.join(dump_dir, fn))
        # The clothing guard: the base layer must be in the same dump and
        # drawn; the skin alone is never rendered.
        if not (part == 1).any() or not (part == 0).any():
            print(f"REFUSED {fn}: dump lacks the base layer (or the body)", file=sys.stderr)
            sys.exit(2)
        if sorted(cols) != ["A", "B"]:
            sys.exit(f"{fn}: expected columns A and B")
        case = f"case{k + 1:02d}"
        labels = meta.get("labels", {"A": "hlab (A)", "B": "meshforge (B)"})
        order = ["A", "B"]
        rng.shuffle(order)
        letters = ["P", "Q"]
        panels = []
        for slot, col in enumerate(order):
            views = []
            # Overview first: the whole fused primitive in the pose, so the
            # base layer is always in the picture even when the close-up
            # frames only skin (a hand, a bare-chested shoulder).
            pc = cols[col]
            lo, hi = pc.min(0), pc.max(0)
            views.append(render(pc, tris, part, (lo + hi) / 2, meta["views"][0], 0.55 * (hi - lo).max()))
            if LAST_BASE_PIXELS == 0:
                print(f"REFUSED {fn}: base layer not visible in the overview", file=sys.stderr)
                sys.exit(2)
            for v in meta["views"]:
                views.append(render(pc, tris, part, meta["center"], v, meta["half"]))
            pimg = np.concatenate(views, axis=0)
            label(pimg, letters[slot], 12, 12)
            panels.append(pimg)
        sep = np.full((panels[0].shape[0], 8, 3), 0.6)
        img = np.concatenate([panels[0], sep, panels[1]], axis=1)
        out = os.path.join(out_dir, f"{case}.png")
        write_png(out, img)
        key[case] = {
            "source": fn,
            "hero": meta["hero"],
            "tier": meta["tier"],
            "clip": meta["clip"],
            "region": meta["region"],
            "P": labels[order[0]],
            "Q": labels[order[1]],
        }
        print(out)
    # Key kept out of the image folder the judges see.
    key_path = sys.argv[4] if len(sys.argv) > 4 else os.path.join(root, "council_key.json")
    os.makedirs(os.path.dirname(os.path.abspath(key_path)), exist_ok=True)
    with open(key_path, "w") as f:
        json.dump({"seed": seed, "cases": key}, f, indent=1)
    # What the judges may see: region and pose only.
    with open(os.path.join(out_dir, "cases.txt"), "w") as f:
        for c, v in key.items():
            f.write(f"{c}: {v['region']} close-up, pose '{v['clip']}', panels P and Q (top: whole figure in the pose; below: close-up views)\n")


if __name__ == "__main__":
    main()
