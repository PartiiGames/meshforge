#!/usr/bin/env python3
"""Fetches the UV benchmark subset (bench-blender/param_subset.json) of the
Mesh Parameterization Benchmark into a cache directory, without downloading
the 3.1 GB dataset zip: the zip's central directory and the listed members
are read with HTTP range requests, and every member is checked against its
pinned sha256. Nothing is committed; CC-BY authors are credited in the
manifest. Python standard library only.

    bench-blender/fetch_param_subset.py [--dir DIR]

DIR defaults to $MESHFORGE_PARAM_DIR, else <repo>/.cache/param-subset (the
directory meshforge-bench and blender_bench.py read). Files already present
with the right sha256 are not fetched again. Exit status 0 only if every
file is present and verified.
"""
import argparse
import hashlib
import io
import json
import os
import sys
import time
import urllib.request
import zipfile

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
MANIFEST = os.path.join(REPO, "bench-blender", "param_subset.json")
UA = {"User-Agent": "meshforge-bench/1 (parameterization subset fetch)"}


def default_dir():
    return os.environ.get("MESHFORGE_PARAM_DIR") or os.path.join(REPO, ".cache", "param-subset")


def get(req, tries=3):
    for k in range(tries):
        try:
            return urllib.request.urlopen(req, timeout=120)
        except OSError as e:
            if k + 1 == tries:
                raise
            print("fetch_param_subset: %s, retrying" % e, file=sys.stderr)
            time.sleep(2 * (k + 1))


class HttpRange(io.RawIOBase):
    """A seekable read-only file over HTTP range requests."""

    def __init__(self, url, size):
        self.url, self.size, self.pos, self.fetched = url, size, 0, 0

    def seekable(self):
        return True

    def readable(self):
        return True

    def tell(self):
        return self.pos

    def seek(self, off, whence=0):
        self.pos = off if whence == 0 else (self.pos + off if whence == 1 else self.size + off)
        return self.pos

    def readinto(self, b):
        n = min(len(b), self.size - self.pos)
        if n <= 0:
            return 0
        rng = "bytes=%d-%d" % (self.pos, self.pos + n - 1)
        data = get(urllib.request.Request(self.url, headers=dict(UA, Range=rng))).read()
        if len(data) != n:
            raise OSError("range %s: got %d bytes, wanted %d (no range support?)" % (rng, len(data), n))
        b[:n] = data
        self.pos += n
        self.fetched += n
        return n


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--dir", default=default_dir())
    args = ap.parse_args()
    man = json.load(open(MANIFEST))
    os.makedirs(args.dir, exist_ok=True)
    want = []
    for f in man["files"]:
        path = os.path.join(args.dir, os.path.basename(f["member"]))
        if os.path.exists(path) and sha256(path) == f["sha256"]:
            continue
        want.append((f, path))
    if want:
        head = get(urllib.request.Request(man["zip_url"], method="HEAD", headers=UA))
        size = int(head.headers["Content-Length"])
        if size != man["zip_bytes"]:
            print("FAILED: %s is %d bytes, manifest says %d" % (man["zip_url"], size, man["zip_bytes"]))
            return 1
        raw = HttpRange(man["zip_url"], size)
        z = zipfile.ZipFile(io.BufferedReader(raw, buffer_size=1 << 16))
        for f, path in want:
            data = z.read(f["member"])
            got = hashlib.sha256(data).hexdigest()
            if got != f["sha256"]:
                print("FAILED: %s sha256 %s, manifest says %s" % (f["member"], got, f["sha256"]))
                return 1
            tmp = path + ".part"
            with open(tmp, "wb") as out:
                out.write(data)
            os.replace(tmp, path)
        print("fetch_param_subset: fetched %d files (%d bytes over HTTP)" % (len(want), raw.fetched))
    bad = [f["member"] for f in man["files"]
           if sha256(os.path.join(args.dir, os.path.basename(f["member"]))) != f["sha256"]]
    if bad:
        print("FAILED: not verified: %s" % ", ".join(bad))
        return 1
    print("fetch_param_subset: %d files verified in %s" % (len(man["files"]), args.dir))
    return 0


if __name__ == "__main__":
    sys.exit(main())
