# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Quality of the procedural texture rows: compares meshforge's maps with
# Blender's baked maps (.texf files from meshforge-bench --mesh-out and
# blender_bench.py --mesh-out). Needs numpy only, so it runs under plain
# python3 or Blender's bundled Python:
#
#   python3 tex_quality.py --cases cases.json --ours DIR --blender DIR [--out q.json]
#   blender -b --python tex_quality.py -- --cases ... (same flags)
#
# compare = "exact": the definitions match (checker, gradient, wave), so the
#   images should agree texel for texel: PSNR, mean / max abs difference,
#   share of texels within 1/255. Gate: PSNR >= 30 dB.
# compare = "stats": different noise hashes (or approximated node trees),
#   so only statistics are comparable: mean, std, histogram distance, and
#   the radial power spectrum (feature size). Reported, judged by eye.
# Every row also reports the seam ratio (tileability: about 1 = seamless,
#   >> 1 = visible seam) of both sides.

import argparse
import json
import os
import struct
import sys

import numpy as np


def read_texf(path):
    with open(path, "rb") as f:
        b = f.read()
    if b[:4] != b"MFTX":
        raise ValueError("%s: not a .texf file" % path)
    w, h, c = struct.unpack("<III", b[4:16])
    return np.frombuffer(b[16:], dtype="<f4").reshape(h, w, c).astype(np.float64)


def seam_ratio(a):
    """Seam difference over the neighbouring differences (maps.rs seam_error)."""
    s = np.abs(a[:, -1] - a[:, 0]).sum() + np.abs(a[-1, :] - a[0, :]).sum()
    i = 0.5 * (np.abs(a[:, 1] - a[:, 0]).sum() + np.abs(a[:, -1] - a[:, -2]).sum()
               + np.abs(a[1, :] - a[0, :]).sum() + np.abs(a[-1, :] - a[-2, :]).sum())
    return float(s / i) if i > 0 else (1.0 if s == 0 else float("inf"))


def spectrum_centroid(a):
    """Radially averaged power-weighted mean frequency (cycles per tile):
    a feature-size measure that does not depend on the noise hash."""
    g = a.mean(axis=2)
    g = g - g.mean()
    p = np.abs(np.fft.fft2(g)) ** 2
    h, w = g.shape
    fy = np.fft.fftfreq(h) * h
    fx = np.fft.fftfreq(w) * w
    r = np.sqrt(fy[:, None] ** 2 + fx[None, :] ** 2)
    tot = p.sum()
    return float((p * r).sum() / tot) if tot > 0 else 0.0


def hist_distance(a, b, bins=64):
    """Earth mover's distance between the value histograms (0..1 range)."""
    lo = min(a.min(), b.min())
    hi = max(a.max(), b.max(), lo + 1e-9)
    ha, _ = np.histogram(a, bins=bins, range=(lo, hi))
    hb, _ = np.histogram(b, bins=bins, range=(lo, hi))
    ca = np.cumsum(ha / max(ha.sum(), 1))
    cb = np.cumsum(hb / max(hb.sum(), 1))
    return float(np.abs(ca - cb).sum() * (hi - lo) / bins)


def compare(ours, theirs, kind, is_normal=False):
    r = {"ours": {"mean": float(ours.mean()), "std": float(ours.std()), "seam_ratio": seam_ratio(ours)},
         "blender": {"mean": float(theirs.mean()), "std": float(theirs.std()), "seam_ratio": seam_ratio(theirs)}}
    if ours.shape != theirs.shape:
        r["error"] = "shape %s vs %s" % (ours.shape, theirs.shape)
        return r, False
    if is_normal:
        on = ours / np.maximum(np.linalg.norm(ours, axis=2, keepdims=True), 1e-9)
        tn = theirs / np.maximum(np.linalg.norm(theirs, axis=2, keepdims=True), 1e-9)
        ang = np.degrees(np.arccos(np.clip((on * tn).sum(axis=2), -1, 1)))
        tilt_o = np.degrees(np.arccos(np.clip(on[:, :, 2], -1, 1)))
        tilt_t = np.degrees(np.arccos(np.clip(tn[:, :, 2], -1, 1)))
        r.update({"mean_tilt_deg": {"ours": float(tilt_o.mean()), "blender": float(tilt_t.mean())},
                  "p95_tilt_deg": {"ours": float(np.percentile(tilt_o, 95)), "blender": float(np.percentile(tilt_t, 95))},
                  "mean_angle_between_deg": float(ang.mean())})
        return r, True
    if kind == "exact":
        d = np.abs(ours - theirs)
        mse = float((d ** 2).mean())
        psnr = float("inf") if mse == 0 else 10 * np.log10(1.0 / mse)
        r.update({"psnr_db": psnr, "mae": float(d.mean()), "max_abs": float(d.max()),
                  "within_1_255": float((d <= 1.0 / 255.0).mean())})
        ok = psnr >= 30.0
        r["gate"] = "psnr >= 30 dB: %s" % ("pass" if ok else "FAIL")
        return r, ok
    r.update({"hist_emd": hist_distance(ours, theirs),
              "spectrum_centroid": {"ours": spectrum_centroid(ours), "blender": spectrum_centroid(theirs)}})
    return r, True


def main():
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else sys.argv[1:]
    ap = argparse.ArgumentParser()
    ap.add_argument("--cases", required=True)
    ap.add_argument("--ours", required=True)
    ap.add_argument("--blender", required=True)
    ap.add_argument("--case", action="append")
    ap.add_argument("--out")
    a = ap.parse_args(argv)
    with open(a.cases) as f:
        cases = [c for c in json.load(f)["cases"] if c.get("op") == "texture" and c.get("status") == "active"]
    if a.case:
        cases = [c for c in cases if c["name"] in a.case]
    res, all_ok = {}, True
    for c in cases:
        name = c["name"]
        kind = c.get("quality", {}).get("compare", "stats")
        row = {}
        for m in c["op_params"].get("blender_maps", ["base_color"]):
            po = os.path.join(a.ours, "%s.%s.texf" % (name, m))
            pb = os.path.join(a.blender, "%s.%s.texf" % (name, m))
            if not (os.path.exists(po) and os.path.exists(pb)):
                row[m] = {"error": "missing %s" % (po if not os.path.exists(po) else pb)}
                all_ok = False
                continue
            row[m], ok = compare(read_texf(po), read_texf(pb), kind if m == "base_color" else "stats",
                                 is_normal=(m == "normal"))
            all_ok &= ok
            print("QUALITY %-24s %-10s %s" % (name, m, json.dumps(row[m])))
        res[name] = row
    if a.out:
        with open(a.out, "w") as f:
            json.dump(res, f, indent=1)
    if not all_ok:
        print("tex_quality: FAILED")
        sys.exit(1)


if __name__ == "__main__":
    main()
