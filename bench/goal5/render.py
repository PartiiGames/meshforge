#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Render the judges' pictures for finished goal-5 runs into anonymous folders.

usage: render.py --root ROOT --bin MESHFORGE --judge-root JDIR --key KEY.json [ASSET ...]
For each run with final.glb: JDIR/<random id>/{sheet,hero,distance,wire}.png and request.txt;
with a pose.json (rigged assets) also pose.png: the same 4 views of the final GLB in that pose.
The id -> asset key goes to KEY.json (keep it where judges never look). Every judge of an asset
sees exactly these files.
"""
import argparse, json, os, pathlib, secrets, subprocess, sys

HERE = pathlib.Path(__file__).resolve().parent
VIEWS = {  # file: preview arguments
    "sheet.png": ["--size", "512"],                                   # front, side, top, iso, labelled
    "hero.png": ["--views", "iso", "--size", "1024", "--no-labels"],  # large 3/4 view
    "distance.png": ["--views", "iso,front", "--size", "128", "--no-labels", "--no-depth-cue"],  # game distance (the depth cue turns small tiles dark: pass 1 judges read a black seat)
    "wire.png": ["--views", "iso", "--size", "768", "--wireframe", "--no-labels"],  # topology
}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("assets", nargs="*"); ap.add_argument("--root", required=True); ap.add_argument("--bin", required=True)
    ap.add_argument("--judge-root", required=True); ap.add_argument("--key", required=True)
    ap.add_argument("--preview-args", default="", help='extra preview arguments for every picture, e.g. "--style beauty"')
    a = ap.parse_args()
    runs = pathlib.Path(a.root) / "runs"
    keyp = pathlib.Path(a.key)
    key = json.loads(keyp.read_text()) if keyp.exists() else {}
    assets = a.assets or sorted(p.name for p in runs.iterdir() if (p / "final.glb").exists())
    for asset in assets:
        glb = runs / asset / "final.glb"
        if not glb.exists():
            print(f"{asset}: no final.glb, skipped"); continue
        jid = next((k for k, v in key.items() if v == asset), None) or secrets.token_hex(3)
        d = pathlib.Path(a.judge_root) / jid
        d.mkdir(parents=True, exist_ok=True)
        extra = a.preview_args.split()
        for name, args in VIEWS.items():
            subprocess.run([a.bin, "preview", str(glb), "-o", str(d / name), *args, *extra], check=True, capture_output=True)
        posef = runs / asset / "pose.json"
        if posef.exists():  # rigged assets: the agent's last pose, applied to the final GLB
            posed = runs / asset / "final.posed.glb"
            subprocess.run([sys.executable, str(HERE / "pose.py"), str(glb), str(posef), str(posed)], check=True, capture_output=True)
            subprocess.run([a.bin, "preview", str(posed), "-o", str(d / "pose.png"), "--size", "512", *extra], check=True, capture_output=True)
        chk = json.loads((runs / asset / "check.json").read_text()) if (runs / asset / "check.json").exists() else {}
        tris = (chk.get("glb") or {}).get("triangles")
        req = (HERE / "prompts" / f"{asset}.txt").read_text().strip()
        (d / "request.txt").write_text(req + (f"\n\nTriangle count of the asset: {tris}\n" if tris is not None else "\n"))
        key[jid] = asset
        print(f"{asset}: {d}")
    keyp.parent.mkdir(parents=True, exist_ok=True)
    keyp.write_text(json.dumps(key, indent=1))
    os.chmod(keyp, 0o600)


if __name__ == "__main__":
    main()
