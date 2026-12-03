#!/usr/bin/env python3
"""Start-up and memory measurements of the native `meshforge` CLI
(scripts/budgets.sh runs it; see docs/budgets.md). Prints one JSON object;
exits 1 if any run fails.

    native.py --bin target/release/meshforge --props scripts/budgets/props \
        --body body.glb --tmp DIR [--runs 50] [--cold-runs 10]

Start-up: wall time from fork to exit of a trivial command, `meshforge ops`
and a one-cube `apply`, the median of --runs runs after one warm-up (page
cache warm). Cold: before each run the binary's pages are dropped from the
page cache with posix_fadvise(DONTNEED) (no root needed); shared libraries
stay cached, so this is "cold binary", not a cold machine.

Peak RSS: ru_maxrss of each child from wait4 (Linux: KiB), for the same
start-up commands, each prop batch (`apply <props/x.json> -o x.glb`) and
auto weights on the body (`weights body.glb --out ...`).
"""
import argparse
import json
import os
import statistics
import subprocess
import sys
import tempfile
import time


def run(argv):
    """(wall ms, peak RSS bytes) of one child run; exits on failure."""
    with tempfile.TemporaryFile() as errf:
        t0 = time.perf_counter_ns()
        p = subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                             stderr=errf)
        _, status, ru = os.wait4(p.pid, 0)
        ms = (time.perf_counter_ns() - t0) / 1e6
        p.returncode = code = os.waitstatus_to_exitcode(status)
        if code != 0:
            errf.seek(0)
            err = errf.read().decode("utf-8", "replace")
            sys.exit(f"native.py: {' '.join(argv)} exited {code}:\n{err[-2000:]}")
    return ms, ru.ru_maxrss * 1024


def evict(path):
    fd = os.open(path, os.O_RDONLY)
    try:
        os.posix_fadvise(fd, 0, 0, os.POSIX_FADV_DONTNEED)
    finally:
        os.close(fd)


def series(argv, runs, cold=False, binary=None):
    ms, rss = [], []
    if not cold:
        run(argv)  # warm-up
    for _ in range(runs):
        if cold:
            evict(binary)
        t, r = run(argv)
        ms.append(t)
        rss.append(r)
    return {
        "runs": runs,
        "median_ms": round(statistics.median(ms), 3),
        "min_ms": round(min(ms), 3),
        "max_ms": round(max(ms), 3),
        "peak_rss_bytes": max(rss),
    }


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", required=True)
    ap.add_argument("--props", required=True)
    ap.add_argument("--body", required=True)
    ap.add_argument("--tmp", required=True)
    ap.add_argument("--runs", type=int, default=50)
    ap.add_argument("--cold-runs", type=int, default=10)
    a = ap.parse_args()
    b = os.path.abspath(a.bin)
    os.makedirs(a.tmp, exist_ok=True)

    cube = ["apply", "-e", '{"op":"create_primitive","kind":"cube","name":"box"}']
    out = {
        "binary_bytes": os.path.getsize(b),
        "start_ops": series([b, "ops"], a.runs),
        "start_cube": series([b] + cube, a.runs),
        "start_cube_cold": series([b] + cube, a.cold_runs, cold=True, binary=b),
        "props": {},
    }
    for f in sorted(os.listdir(a.props)):
        if not f.endswith(".json"):
            continue
        name = f[:-5]
        ms, rss = run([b, "apply", os.path.join(a.props, f), "-o",
                       os.path.join(a.tmp, name + ".glb")])
        out["props"][name] = {"ms": round(ms, 3), "peak_rss_bytes": rss}
    ms, rss = run([b, "weights", a.body, "--out", os.path.join(a.tmp, "body_weighted.glb"),
                   "--json"])
    out["body"] = {"file": os.path.basename(a.body), "ms": round(ms, 3), "peak_rss_bytes": rss}
    print(json.dumps(out))


if __name__ == "__main__":
    main()
