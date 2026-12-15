# SPDX-License-Identifier: MIT OR Apache-2.0
# Brim droop and shape error of cloth-hat runs (ours or Blender's), same code
# for both:  python3 cloth_hat_measure.py <scene-dir> <run-dir>... [--frame N]
# - droop: per azimuth, brim edge vertex against the band vertex below it,
#   in the hat's own frame (axis: band centroid -> crown top): mm below the
#   band's plane and the angle below horizontal (rest: 0, a flat brim);
#   mean and max over the 128 azimuths.
# - shape: RMS and max distance of every vertex from the modelled hat after
#   the best rigid fit (Kabsch), mm.
# - speed: RMS vertex speed over the last frame (m/s).
import json, sys
import numpy as np
args = [x for x in sys.argv[1:]]
frame = None
if "--frame" in args:
    i = args.index("--frame"); frame = int(args[i + 1]); del args[i:i + 2]
s = json.load(open(args[0] + "/scene.json"))
R = np.array(s["cloth"]["verts"], dtype=np.float64)
E, B, T = np.array(s["brim_edge"]), np.array(s["band"]), s["top"]
fps = s["fps"]
for d in args[1:]:
    F = np.fromfile(d + "/frames.bin", dtype="<f4").reshape(-1, len(R), 3).astype(np.float64)
    k = len(F) - 1 if frame is None else frame
    X = F[k]
    c = X[B].mean(0); ax = X[T] - c; ax /= np.linalg.norm(ax)
    dv = X[E] - X[B]
    vert = dv @ ax
    hor = np.linalg.norm(dv - np.outer(vert, ax), axis=1)
    ang = np.degrees(np.arctan2(-vert, hor))
    mr, mx = R.mean(0), X.mean(0)
    H = (R - mr).T @ (X - mx)
    U, S_, Vt = np.linalg.svd(H)
    D = np.diag([1, 1, np.sign(np.linalg.det(Vt.T @ U.T))])
    Rot = Vt.T @ D @ U.T
    err = np.linalg.norm((R - mr) @ Rot.T + mx - X, axis=1)
    sp = np.sqrt(((F[k] - F[k - 1]) ** 2).sum(1).mean()) * fps
    try:
        r = json.load(open(d + "/result.json"))
    except Exception:
        r = {}
    print(json.dumps({"run": d, "frame": k, "droop_mm_mean": round(-vert.mean() * 1e3, 2), "droop_mm_max": round(-vert.min() * 1e3, 2),
        "droop_deg_mean": round(ang.mean(), 2), "droop_deg_max": round(ang.max(), 2),
        "shape_rms_mm": round(np.sqrt((err ** 2).mean()) * 1e3, 2), "shape_max_mm": round(err.max() * 1e3, 2),
        "rms_speed": round(sp, 4), "ms": round(r.get("frames_ms", 0), 1), "peak_rss_kb": r.get("peak_rss_kb")}))
