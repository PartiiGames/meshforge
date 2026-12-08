#!/usr/bin/env python3
"""Fetches the scenes in bench-blender/scenes.json into a cache directory and
writes each scene's OBJ with bench-blender/scene_export.py (headless Blender,
untimed). Nothing is committed. Python standard library only.

    bench-blender/fetch_scene.py --blender BLENDER [--dir DIR] [NAME ...]

DIR defaults to $MESHFORGE_SCENE_DIR, else <repo>/.cache/scenes (the
directory meshforge-bench and blender_bench.py read). A zip or OBJ already
present with the right sha256 is not made again. Exit status 0 only if every
requested scene's OBJ is present and matches its pinned sha256.
"""
import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import time
import urllib.request
import zipfile

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
MANIFEST = os.path.join(REPO, "bench-blender", "scenes.json")
UA = {"User-Agent": "meshforge-bench/1 (scene fetch)"}


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for b in iter(lambda: fh.read(1 << 20), b""):
            h.update(b)
    return h.hexdigest()


def download(url, dest, tries=3):
    for k in range(tries):
        try:
            with urllib.request.urlopen(urllib.request.Request(url, headers=UA), timeout=300) as r, \
                    open(dest + ".part", "wb") as fh:
                shutil.copyfileobj(r, fh, 1 << 20)
            os.replace(dest + ".part", dest)
            return
        except OSError as e:
            if k + 1 == tries:
                raise
            print("fetch_scene: %s, retrying" % e, file=sys.stderr)
            time.sleep(5 * (k + 1))


def extract(zpath, dest):
    """Extracts every member under dest; refuses absolute or '..' paths."""
    root = os.path.realpath(dest)
    with zipfile.ZipFile(zpath) as z:
        for m in z.infolist():
            out = os.path.realpath(os.path.join(root, m.filename))
            if not out.startswith(root + os.sep):
                raise RuntimeError("zip member outside the target: %r" % m.filename)
        z.extractall(root)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--blender", required=True)
    ap.add_argument("--dir", default=os.environ.get("MESHFORGE_SCENE_DIR") or os.path.join(REPO, ".cache", "scenes"))
    ap.add_argument("names", nargs="*")
    a = ap.parse_args()
    man = json.load(open(MANIFEST))["scenes"]
    names = a.names or sorted(man)
    os.makedirs(a.dir, exist_ok=True)
    bad = 0
    for name in names:
        s = man[name]
        obj = os.path.join(a.dir, name + ".obj")
        if os.path.exists(obj) and sha256(obj) == s["obj_sha256"]:
            print("fetch_scene: %s.obj verified" % name)
            continue
        zpath = os.path.join(a.dir, name + ".zip")
        if not (os.path.exists(zpath) and sha256(zpath) == s["zip_sha256"]):
            print("fetch_scene: downloading %s" % s["zip_url"])
            download(s["zip_url"], zpath)
            got = sha256(zpath)
            if got != s["zip_sha256"]:
                print("FAILED: %s sha256 %s, manifest says %s" % (zpath, got, s["zip_sha256"]))
                bad += 1
                continue
        xdir = os.path.join(a.dir, name)
        shutil.rmtree(xdir, ignore_errors=True)
        os.makedirs(xdir)
        extract(zpath, xdir)
        cmd = [a.blender, "-b", "--factory-startup", os.path.join(xdir, s["blend"]),
               "--python", os.path.join(REPO, "bench-blender", "scene_export.py"), "--",
               "--scene", s["blender_scene"], "--out", obj]
        r = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        line = [l for l in r.stdout.splitlines() if l.startswith("SCENE_EXPORT")]
        print("\n".join(line) or r.stdout[-4000:])
        got = sha256(obj) if os.path.exists(obj) else None
        if r.returncode != 0 or got != s["obj_sha256"]:
            print("FAILED: %s export (exit %d) sha256 %s, manifest says %s"
                  % (name, r.returncode, got, s["obj_sha256"]))
            bad += 1
    sys.exit(1 if bad else 0)


main()
