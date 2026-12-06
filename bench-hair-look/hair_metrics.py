#!/usr/bin/env python3
# Hair score: measurable comparisons of meshforge hair against Blender on the
# same groom inputs. Method, metrics and pass thresholds: bench-blender/README.md
# ("Hair score").
#
#   python3 bench-hair-look/hair_metrics.py images <run_dir> [--json out.json]
#       Per groom folder (from bench-hair-look/run.sh): mf_v<k>.png / mf_a<k>.png
#       (meshforge colour + hair coverage) against bl_v<k>.png / bl_a<k>.png
#       (Blender Cycles colour + coverage), and bl2_v<k>.png (Blender again with
#       another seed: the noise floor, what Blender scores against itself).
#   python3 bench-hair-look/hair_metrics.py geom <ours.bin> <blender.bin> [--distribution] [--json out.json]
#       Two curve sets (MFH1 files, see crates/meshforge-cli/src/hair_look.rs)
#       grown from the same roots/guides: geometry metrics.
#
# Needs numpy; PNG I/O through Pillow, or Blender's bpy when run as
# `blender -b --python hair_metrics.py -- images <run_dir>`. FLIP needs the
# BSD-3 `flip-evaluator` package (NVIDIA, pinned 1.7; installed at bench time,
# never vendored); without it the FLIP column is null.
import glob, json, math, os, struct, sys
import numpy as np

# ---------------------------------------------------------------- pass thresholds
# Image metrics are compared with Blender's own seed-to-seed floor where that
# matters (noise, fine strand placement): see README.
THRESH = {
    "flip_mean_max": 0.12,        # NVIDIA FLIP (LDR), mean over the hair mask
    "ssim_min": 0.80,             # luminance SSIM over the hair mask
    "psnr_min_db": 26.0,          # PSNR (sRGB, 0..1) over the hair mask
    "coverage_iou_min": 0.90,     # soft IoU of the hair coverage blurred over 1.5 px
    "orient_err_max_deg": 12.0,   # coherence-weighted orientation-field error
    "color_de_max": 6.0,          # CIELAB dE76 of the mean hair colour
    "speedup_min": 5.0,           # Blender s per view / meshforge s per view
    # geometry (normalised by the surface bounding-box diagonal)
    "chamfer_max": 0.005,
    "hausdorff_p95_max": 0.02,
    "tangent_mean_max_deg": 10.0,
    "length_ks_max": 0.10,
    "curvature_ks_max": 0.15,
    "voxel_iou_min": 0.85,
}


def load_png(path):
    """float32 HxWxC in 0..1 (sRGB values as stored), top row first."""
    try:
        from PIL import Image
        im = Image.open(path)
        mode = "RGBA" if im.mode in ("RGBA", "LA") else "RGB"
        return np.asarray(im.convert(mode)).astype(np.float32) / 255.0
    except ImportError:
        import bpy
        im = bpy.data.images.load(path)
        im.colorspace_settings.name = "Non-Color"
        w, h = im.size
        c = im.channels
        a = np.array(im.pixels[:], dtype=np.float32).reshape(h, w, 4 if c == 4 else c)[::-1]
        bpy.data.images.remove(im)
        return a


def srgb_to_lin(a):
    return np.where(a <= 0.04045, a / 12.92, ((a + 0.055) / 1.055) ** 2.4)


def lab(rgb):
    lin = srgb_to_lin(np.clip(rgb, 0, 1))
    m = np.array([[0.4124, 0.3576, 0.1805], [0.2126, 0.7152, 0.0722], [0.0193, 0.1192, 0.9505]])
    xyz = lin @ m.T / np.array([0.9505, 1.0, 1.089])
    f = np.where(xyz > (6 / 29) ** 3, np.cbrt(xyz), xyz / (3 * (6 / 29) ** 2) + 4 / 29)
    return np.stack([116 * f[..., 1] - 16, 500 * (f[..., 0] - f[..., 1]), 200 * (f[..., 1] - f[..., 2])], -1)


def gauss(img, sigma):
    r = max(1, int(3 * sigma + 0.5))
    x = np.arange(-r, r + 1, dtype=np.float32)
    k = np.exp(-0.5 * (x / sigma) ** 2)
    k /= k.sum()
    p = np.pad(img, ((r, r), (0, 0)), mode="edge")
    out = sum(k[i] * p[i:i + img.shape[0]] for i in range(2 * r + 1))
    p = np.pad(out, ((0, 0), (r, r)), mode="edge")
    return sum(k[i] * p[:, i:i + img.shape[1]] for i in range(2 * r + 1))


def luma(rgb):
    return rgb[..., :3] @ np.array([0.2126, 0.7152, 0.0722], dtype=np.float32)


def ssim_map(a, b):
    c1, c2 = 0.01 ** 2, 0.03 ** 2
    ma, mb = gauss(a, 1.5), gauss(b, 1.5)
    va = gauss(a * a, 1.5) - ma * ma
    vb = gauss(b * b, 1.5) - mb * mb
    cv = gauss(a * b, 1.5) - ma * mb
    return ((2 * ma * mb + c1) * (2 * cv + c2)) / ((ma * ma + mb * mb + c1) * (va + vb + c2))


def orientation(l):
    """Structure-tensor orientation (radians) and coherence per pixel."""
    s = gauss(l, 1.0)
    gy, gx = np.gradient(s)
    jxx, jyy, jxy = gauss(gx * gx, 2.5), gauss(gy * gy, 2.5), gauss(gx * gy, 2.5)
    theta = 0.5 * np.arctan2(2 * jxy, jxx - jyy)
    tr = jxx + jyy
    det = np.sqrt((jxx - jyy) ** 2 + 4 * jxy * jxy)
    coh = np.where(tr > 1e-12, det / np.maximum(tr, 1e-12), 0.0) ** 2
    return theta, coh


def flip_mean_map(ref, test):
    try:
        import flip_evaluator as fe
    except ImportError:
        return None
    err, _, _ = fe.evaluate(np.ascontiguousarray(ref[..., :3]), np.ascontiguousarray(test[..., :3]), "LDR",
                            inputsRGB=True, applyMagma=False)
    return np.asarray(err)[..., 0]


def compare_images(ref, ref_a, test, test_a):
    """Metrics of `test` against `ref` (both HxWx3 sRGB, alphas HxW)."""
    union = np.maximum(ref_a, test_a) > 0.1
    both = (ref_a > 0.5) & (test_a > 0.5)
    n = int(union.sum())
    if n == 0:
        return None
    d = (ref[..., :3] - test[..., :3])[union]
    mse = float(np.mean(d * d))
    psnr = 99.0 if mse <= 0 else 10 * math.log10(1.0 / mse)
    sm = ssim_map(luma(ref), luma(test))
    fm = flip_mean_map(ref, test)
    ra, ta = ref_a > 0.5, test_a > 0.5
    iou_bin = float((ra & ta).sum() / max(1, (ra | ta).sum()))
    soft = float(np.minimum(ref_a, test_a).sum() / max(1e-6, np.maximum(ref_a, test_a).sum()))
    # Coverage agreement as density: strands thinner than a pixel make a
    # 0.5 cut noisy (fur), so compare the alphas blurred over ~1.5 px.
    rb, tb = gauss(ref_a, 1.5), gauss(test_a, 1.5)
    iou = float(np.minimum(rb, tb).sum() / max(1e-6, np.maximum(rb, tb).sum()))
    th_r, co_r = orientation(luma(ref))
    th_t, co_t = orientation(luma(test))
    dth = np.abs(np.angle(np.exp(2j * (th_r - th_t)))) / 2  # 0..pi/2
    w = np.minimum(co_r, co_t) * both
    orient = float(np.degrees((dth * w).sum() / max(1e-9, w.sum())))
    if both.sum() > 0:
        de = float(np.linalg.norm(lab(ref[..., :3][both]).mean(0) - lab(test[..., :3][both]).mean(0)))
    else:
        de = None
    return {
        "mask_px": n,
        "flip": None if fm is None else float(fm[union].mean()),
        "ssim": float(sm[union].mean()),
        "psnr_db": round(psnr, 2),
        "coverage_iou": round(iou, 4),
        "coverage_iou_binary": round(iou_bin, 4),
        "coverage_soft_iou": round(soft, 4),
        "orient_err_deg": round(orient, 2),
        "color_de": None if de is None else round(de, 2),
    }


def mean_dict(rows):
    keys = [k for k in rows[0] if isinstance(rows[0][k], (int, float))]
    out = {}
    for k in keys:
        v = [r[k] for r in rows if r.get(k) is not None]
        out[k] = round(float(np.mean(v)), 4) if v else None
    return out


def images(run_dir):
    res = {"thresholds": THRESH, "grooms": {}}
    for gdir in sorted(glob.glob(os.path.join(run_dir, "*"))):
        if not os.path.isdir(gdir):
            continue
        g = os.path.basename(gdir)
        views = sorted(glob.glob(os.path.join(gdir, "mf_v*.png")))
        rows, floor = [], []
        for mv in views:
            k = mv[mv.rindex("_v") + 2:-4]
            p = lambda n: os.path.join(gdir, n % k)
            if not (os.path.exists(p("bl_v%s.png")) and os.path.exists(p("bl_a%s.png")) and os.path.exists(p("mf_a%s.png"))):
                continue
            bl, mf = load_png(p("bl_v%s.png")), load_png(p("mf_v%s.png"))
            bla = load_png(p("bl_a%s.png"))[..., 3]
            mfa = load_png(p("mf_a%s.png"))[..., 0]
            r = compare_images(bl, bla, mf, mfa)
            if r:
                rows.append(r)
            if os.path.exists(p("bl2_v%s.png")):
                f = compare_images(bl, bla, load_png(p("bl2_v%s.png")), bla)
                if f:
                    floor.append(f)
        if not rows:
            continue
        entry = {"views": rows, "mean": mean_dict(rows)}
        if floor:
            entry["blender_floor"] = mean_dict(floor)
        try:
            mr = json.load(open(os.path.join(run_dir, "mf_run.json")))
            mrow = next(r for r in mr["rows"] if r["groom"] == g)
            mf_s = (sum(v["ms"] for v in mrow["views"]) / len(mrow["views"]) + mrow.get("maps_ms", 0) / len(mrow["views"])) / 1e3
            br = json.load(open(os.path.join(gdir, "bl_run.json")))
            bl_s = sum(v["s"] for v in br["views"]) / len(br["views"])
            entry["speed"] = {"meshforge_s_per_view": round(mf_s, 3), "blender_s_per_view": round(bl_s, 2),
                              "speedup": round(bl_s / max(mf_s, 1e-6), 1), "blender_samples": br.get("samples")}
        except (OSError, StopIteration, KeyError, ValueError):
            pass
        m = entry["mean"]
        checks = {
            "flip": m.get("flip") is not None and m["flip"] <= THRESH["flip_mean_max"],
            "ssim": m["ssim"] >= THRESH["ssim_min"],
            "psnr": m["psnr_db"] >= THRESH["psnr_min_db"],
            "coverage_iou": m["coverage_iou"] >= THRESH["coverage_iou_min"],
            "orientation": m["orient_err_deg"] <= THRESH["orient_err_max_deg"],
            "color": m.get("color_de") is not None and m["color_de"] <= THRESH["color_de_max"],
        }
        if "speed" in entry:
            checks["speed"] = entry["speed"]["speedup"] >= THRESH["speedup_min"]
        checks = {k: bool(v) for k, v in checks.items()}
        entry["pass"] = checks
        entry["passed"] = f"{sum(checks.values())}/{len(checks)}"
        res["grooms"][g] = entry
    return res


# ---------------------------------------------------------------- geometry

def load_mfh1(path):
    """MFH1 (hair-look groom) or MFHC (bench result curves)."""
    raw = open(path, "rb").read()
    if raw[:4] == b"MFHC":
        _, nc, npnt = struct.unpack_from("<III", raw, 4)
        o = 16
    else:
        assert raw[:4] == b"MFH1", path
        nc, npnt = struct.unpack_from("<II", raw, 4)
        o = 12
    off = np.frombuffer(raw, "<u4", nc + 1, o); o += 4 * (nc + 1)
    pos = np.frombuffer(raw, "<f4", npnt * 3, o).reshape(-1, 3).astype(np.float64)
    return off.astype(np.int64), pos


def strand_ids(off):
    return np.repeat(np.arange(len(off) - 1), np.diff(off))


def tangents(off, pos):
    t = np.zeros_like(pos)
    nxt = np.minimum(np.arange(len(pos)) + 1, np.repeat(off[1:] - 1, np.diff(off)))
    prv = np.maximum(np.arange(len(pos)) - 1, np.repeat(off[:-1], np.diff(off)))
    t = pos[nxt] - pos[prv]
    return t / np.maximum(np.linalg.norm(t, axis=1, keepdims=True), 1e-12)


def nn(q, r, chunk=512):
    """Nearest neighbour of each q in r (brute force in chunks): (dist, index)."""
    d = np.empty(len(q))
    idx = np.empty(len(q), dtype=np.int64)
    rr = (r * r).sum(1)
    for i in range(0, len(q), chunk):
        qq = q[i:i + chunk]
        dd = (qq * qq).sum(1)[:, None] - 2 * qq @ r.T + rr[None]
        j = dd.argmin(1)
        idx[i:i + chunk] = j
        d[i:i + chunk] = np.sqrt(np.maximum(dd[np.arange(len(qq)), j], 0))
    return d, idx


def ks_w1(a, b):
    a, b = np.sort(a), np.sort(b)
    allv = np.concatenate([a, b])
    allv.sort()
    ca = np.searchsorted(a, allv, side="right") / len(a)
    cb = np.searchsorted(b, allv, side="right") / len(b)
    ks = float(np.abs(ca - cb).max())
    w1 = float(np.sum(np.abs(ca - cb)[:-1] * np.diff(allv)))
    return ks, w1


def curvature(off, pos):
    out = []
    for s in range(len(off) - 1):
        p = pos[off[s]:off[s + 1]]
        if len(p) < 3:
            continue
        e = np.diff(p, axis=0)
        l = np.linalg.norm(e, axis=1)
        u = e / np.maximum(l[:, None], 1e-12)
        c = np.clip((u[1:] * u[:-1]).sum(1), -1, 1)
        out.append(np.arccos(c) / np.maximum(0.5 * (l[1:] + l[:-1]), 1e-9))
    return np.concatenate(out) if out else np.zeros(1)


def clump_spread(off, pos, k=8, frac=0.75, sample=4000, seed=0):
    """Mean distance of a strand's point at `frac` arc length to the mean of
    its k root-nearest neighbours' points at the same fraction (small =
    tight clumps), normalised by the mean root spacing to those neighbours."""
    n = len(off) - 1
    rng = np.random.default_rng(seed)
    sel = rng.choice(n, min(n, sample), replace=False)
    roots = pos[off[:-1]]
    at = np.array([pos[off[s] + int(round(frac * (off[s + 1] - off[s] - 1)))] for s in range(n)])
    d, out = [], []
    rr = (roots * roots).sum(1)
    for s in sel:
        dd = rr - 2 * roots @ roots[s] + roots[s] @ roots[s]
        nb = np.argpartition(dd, k + 1)[:k + 1]
        nb = nb[nb != s][:k]
        sp = np.sqrt(np.maximum(dd[nb], 0)).mean()
        out.append(np.linalg.norm(at[s] - at[nb].mean(0)) / max(sp, 1e-9))
    return float(np.mean(out))


def root_cv(off, pos, cell):
    roots = pos[off[:-1]]
    keys = np.floor(roots / cell).astype(np.int64)
    _, counts = np.unique(keys, axis=0, return_counts=True)
    return float(counts.std() / max(counts.mean(), 1e-9))


def voxels(off, pos, cell):
    # Points plus segment midpoints.
    sid = strand_ids(off)
    same = sid[1:] == sid[:-1]
    mids = 0.5 * (pos[1:] + pos[:-1])[same]
    pts = np.concatenate([pos, mids])
    return set(map(tuple, np.floor(pts / cell).astype(np.int64)))


def geom(a_path, b_path, sample=20000, seed=0, distribution=False):
    oa, pa = load_mfh1(a_path)
    ob, pb = load_mfh1(b_path)
    lo = np.minimum(pa.min(0), pb.min(0))
    hi = np.maximum(pa.max(0), pb.max(0))
    scale = float(np.linalg.norm(hi - lo))
    rng = np.random.default_rng(seed)
    ia = rng.choice(len(pa), min(len(pa), sample), replace=False)
    ib = rng.choice(len(pb), min(len(pb), sample), replace=False)
    ta, tb = tangents(oa, pa), tangents(ob, pb)
    dab, jab = nn(pa[ia], pb[ib])
    dba, _ = nn(pb[ib], pa[ia])
    ang = np.degrees(np.arccos(np.clip(np.abs((ta[ia] * tb[ib][jab]).sum(1)), 0, 1)))
    la = np.array([np.linalg.norm(np.diff(pa[oa[s]:oa[s + 1]], axis=0), axis=1).sum() for s in range(len(oa) - 1)])
    lb = np.array([np.linalg.norm(np.diff(pb[ob[s]:ob[s + 1]], axis=0), axis=1).sum() for s in range(len(ob) - 1)])
    ks_l, w_l = ks_w1(la, lb)
    ca, cb = curvature(oa, pa), curvature(ob, pb)
    ks_c, w_c = ks_w1(ca, cb)
    cell = scale / 100
    va, vb = voxels(oa, pa, cell), voxels(ob, pb, cell)
    r = {
        "strands": [len(oa) - 1, len(ob) - 1],
        "points": [len(pa), len(pb)],
        "scale_m": round(scale, 4),
        "chamfer": round(float(0.5 * (dab.mean() + dba.mean())) / scale, 6),
        "hausdorff": round(float(max(dab.max(), dba.max())) / scale, 6),
        "hausdorff_p95": round(float(max(np.percentile(dab, 95), np.percentile(dba, 95))) / scale, 6),
        "tangent_mean_deg": round(float(ang.mean()), 2),
        "tangent_p95_deg": round(float(np.percentile(ang, 95)), 2),
        "length_ks": round(ks_l, 4),
        "length_w1_rel": round(w_l / max(lb.mean(), 1e-9), 4),
        "curvature_ks": round(ks_c, 4),
        "curvature_w1_rel": round(w_c / max(cb.mean(), 1e-9), 4),
        "clump_spread": [round(clump_spread(oa, pa), 3), round(clump_spread(ob, pb), 3)],
        "root_density_cv": [round(root_cv(oa, pa, scale / 40), 3), round(root_cv(ob, pb, scale / 40), 3)],
        "voxel_iou": round(len(va & vb) / max(1, len(va | vb)), 4),
        "length_mean_m": [round(float(la.mean()), 5), round(float(lb.mean()), 5)],
    }
    if len(oa) == len(ob) and np.array_equal(oa, ob):
        # Same topology: corresponding points (strand i, point j) directly.
        dp = np.linalg.norm(pa - pb, axis=1) / scale
        tp = np.degrees(np.arccos(np.clip(np.abs((ta * tb).sum(1)), 0, 1)))
        r["paired"] = {"mean": round(float(dp.mean()), 6), "p95": round(float(np.percentile(dp, 95)), 6),
                       "max": round(float(dp.max()), 6), "tangent_mean_deg": round(float(tp.mean()), 2),
                       "tangent_p95_deg": round(float(np.percentile(tp, 95)), 2)}
    # Seeded steps (frizz, curl, clump) use different random streams: judge
    # them on distributions, not point by point.
    use_paired = "paired" in r and not distribution
    tan_mean = r["paired"]["tangent_mean_deg"] if use_paired else r["tangent_mean_deg"]
    r["pass"] = {
        "chamfer": (r["paired"]["mean"] if use_paired else r["chamfer"]) <= THRESH["chamfer_max"],
        "hausdorff_p95": r["hausdorff_p95"] <= THRESH["hausdorff_p95_max"],
        "tangent": tan_mean <= THRESH["tangent_mean_max_deg"],
        # KS alone fails equal-length grooms that differ by rounding (trim).
        "length": r["length_ks"] <= THRESH["length_ks_max"] or r["length_w1_rel"] <= 0.01,
        "curvature": r["curvature_ks"] <= THRESH["curvature_ks_max"],
        "voxel_iou": r["voxel_iou"] >= THRESH["voxel_iou_min"],
    }
    r["pass"] = {k: bool(v) for k, v in r["pass"].items()}
    return r


def table(res):
    lines = ["| groom | FLIP | SSIM | PSNR dB | cov IoU | orient deg | colour dE | mf s/view | Blender s/view | speedup | passed |",
             "|---|---|---|---|---|---|---|---|---|---|---|"]
    f = lambda v, d=3: "-" if v is None else (f"{v:.{d}f}" if isinstance(v, float) else str(v))
    for g, e in res["grooms"].items():
        m, sp = e["mean"], e.get("speed", {})
        lines.append(f"| {g} | {f(m.get('flip'))} | {f(m['ssim'])} | {f(m['psnr_db'], 1)} | {f(m['coverage_iou'])} | "
                     f"{f(m['orient_err_deg'], 1)} | {f(m.get('color_de'), 1)} | {f(sp.get('meshforge_s_per_view'), 2)} | "
                     f"{f(sp.get('blender_s_per_view'), 1)} | {f(sp.get('speedup'), 1)}x | {e['passed']} |")
        if "blender_floor" in e:
            b = e["blender_floor"]
            lines.append(f"| {g} (Blender seed floor) | {f(b.get('flip'))} | {f(b['ssim'])} | {f(b['psnr_db'], 1)} | {f(b['coverage_iou'])} | "
                         f"{f(b['orient_err_deg'], 1)} | {f(b.get('color_de'), 1)} | | | | |")
    return "\n".join(lines)


def main(argv):
    if not argv or argv[0] not in ("images", "geom"):
        print(__doc__ or "usage: hair_metrics.py images <run_dir> | geom <a.bin> <b.bin>")
        return 2
    out = argv[argv.index("--json") + 1] if "--json" in argv else None
    if argv[0] == "images":
        res = images(argv[1])
        print(table(res))
    else:
        res = geom(argv[1], argv[2], distribution="--distribution" in argv)
        print(json.dumps(res, indent=1))
    if out:
        json.dump(res, open(out, "w"), indent=1)
    return 0


if __name__ == "__main__":
    a = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else sys.argv[1:]
    rc = main(a)
    if "bpy" not in sys.modules:
        sys.exit(rc)
