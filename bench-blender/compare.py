#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Print a Markdown score-card from blender.json and meshforge.json of one node.

  compare.py bench-results/<node>/<date>            # dir holding both files
  compare.py --blender blender.json --meshforge meshforge.json \
             --quality quality.json [--stat median]

Every speed row comes with its quality result from the same run
(quality.json, written by bench-quality from both sides' result meshes):
what was checked, the numbers and a verdict (match / within tolerance /
differs). A case without a quality result gets no speed number: its row says
"withheld", it is left out of the mean, and the exit code is 1. A cloth row
whose two sides do not run self-collision alike (on in one and off in the
other, or Blender's self distance more than 1 % from ours) also makes the
exit code 1.

Speed-up = Blender time / meshforge time (above 1 means meshforge is faster).
A case whose meshforge result has `extra.repeated_edits` (vertex_normals: the
cached path, topology index reused) gets a second row, "<case> (repeated
edits)", against the same Blender time; that row is informational and is not
counted in the geometric mean or the 2x tally.
A case marked `"board": "no_blender_equivalent"` in cases.json (copied into
meshforge.json) has no Blender op that does the same thing (bake_thickness:
Blender's closest stand-in measures something else): its speed is printed
in brackets with that note and left out of the geometric mean and the 2x tally.
A case marked `"board": "denoised_matched_psnr"` runs ours with its
`meshforge_params` (fewer samples plus the opt-in denoise) against Blender's
default bake: its speed is printed in brackets with that label, beside the
raw default row, and is likewise left out of the geometric mean and the tally;
its quality columns show both PSNRs against the converged reference, and
the label carries the denoise's mean bias (ours' mean over Blender's, from
the quality metrics). When the two sides' converged references agree by less
than REFS_AGREE_MIN_DB, or the case is marked
`"board": "denoised_no_claim"`, the row says "no claim" instead. A case in the
cases files whose params ask for a denoise pass (denoise > 0) and that has no
board kind is treated as `denoised_matched_psnr`, so it never counts as a plain row.
Only rows whose quality verdict is "match" or "within tolerance" count in the
geometric mean and the tally. A row judged against a converged reference whose
sha differs from bench-blender/refs/SHA256SUMS, or judged when that file could
not be read, or read from $MESHFORGE_BENCH_REFS without a listed sum, makes
no claim (bracketed, with a WARNING), raw rows included.
Any other verdict brackets the speed: "differs"
or "worse than Blender" as "quality differs", unjudged or reported verdicts as
"not judged: <verdict>". A denoised row claims matched PSNR only with a
claiming verdict and references that agree by REFS_AGREE_MIN_DB or more in the
same run; otherwise it says "no claim". `"board": "no_claim"` (with an optional
`board_note`) brackets a row as "no claim", and an unknown board kind is bracketed as such. A
meshforge result without a board kind takes the one in cases.json /
cases-bake.json (or --cases files). "(repeated edits)" rows follow the same
bracket rules and are never counted.
A case whose `quality` has `clamp` (the scene lightmap rows) is judged by
bench-quality on min(value, clamp) (PSNR/SSIM of channel 0 on interior
texels, peak 1); its `metrics.full_range` adds, unclamped on the same texels,
the relative mean error per channel and the share of texels where one side
is 0 and the other is not (README "Scene lightmap quality metric").
A case marked `"board": "reference"` is a weaker setting of another row's
Blender side, kept for comparison only (hair_cards_bake_50k and
hair_cards_bake_50k_ss4: Blender bakes every card sharing an atlas cell in
turn, not a careful-user setup; the claim uses hair_cards_bake_50k_careful;
uv_udim_pack: headless Blender packs every island into tile 1001, see README):
also bracketed and left out.
A case marked `"board": "coverage_caveat"` (hair_cards_bake_50k_careful)
carries a speed claim made separately in the README ("Hair-card bake") with a
stated caveat: the silhouette is no worse but coverage accuracy is worse than
Blender's. It is bracketed with that note and left out of the geometric mean
and the 2x tally.
The memory table follows the speed table: a memory ratio reaches the memory
geometric mean only when the row's speed counts (judged "match" / "within
tolerance", no board kind, output counts match, a time on both sides); every
other ratio is printed in brackets with the same reason.
A second table gives peak memory per op from the untimed memory pass of the
same run (README "Peak memory"): the op's own extra resident memory (peak RSS
during the op minus RSS just before it), Blender/ours ratio (above 1 means
meshforge uses less), and both processes' absolute peaks.
Standard library only.
"""

import argparse
import json
import math
import os
import sys

COUNT_KEYS = ("verts", "edges", "faces")
# Below this PSNR between our and Blender's converged references, a
# PSNR-matched claim against Blender's reference is not meaningful.
REFS_AGREE_MIN_DB = 30.0


# Quality verdicts that back a speed claim; every other verdict (unjudged,
# reported, differs, worse) keeps the row out of the mean.
CLAIM_VERDICTS = ("match", "within tolerance")
# Board kinds a case may carry in cases.json; any other value is bracketed.
BOARD_KINDS = ("no_blender_equivalent", "reference", "denoised_matched_psnr", "denoised_no_claim", "no_claim",
               "coverage_caveat")


def denoise_note(qc):
    """('mean bias +0.3%' (ours vs Blender), references' agreement in dB or None), from bake quality metrics."""
    mt = ((qc or {}).get("metrics") or {})
    mean = mt.get("mean") or {}
    mm, mb = mean.get("meshforge"), mean.get("blender")
    bias = "mean bias %+.1f%%" % (100.0 * (mm / mb - 1.0)) if mm is not None and mb else "mean bias –"
    agree = (((mt.get("vs_meshforge_reference") or {}).get("references_agree")) or {}).get("psnr_db")
    return bias, agree


def ref_problem(qc):
    """Why no row may claim against this row's converged references, or None:
    a reference sha that differs from bench-blender/refs/SHA256SUMS, or a
    sums file bench-quality could not read (nothing verified)."""
    rc = (((qc or {}).get("metrics") or {}).get("reference_check")) or {}
    if not rc:
        return None
    if (rc.get("sums") or {}).get("status") == "missing":
        return "refs/SHA256SUMS not readable, references not verified"
    if ref_mismatches(qc):
        return "ref sha differs from refs/SHA256SUMS"
    if ref_unlisted(qc):
        return "ref from $MESHFORGE_BENCH_REFS not listed in refs/SHA256SUMS"
    return None


def ref_unlisted(qc):
    """Paths of converged references read from $MESHFORGE_BENCH_REFS (not
    made in this run) that bench-blender/refs/SHA256SUMS does not list:
    nothing vouches for them. Same-run references from the run folder are
    fine unlisted."""
    rc = (((qc or {}).get("metrics") or {}).get("reference_check")) or {}
    if (rc.get("sums") or {}).get("status") == "missing":
        return []
    return [v.get("path", "?") for k, v in rc.items()
            if k != "sums" and isinstance(v, dict) and v.get("source") == "env" and v.get("listed_sha256") is None]


def ref_mismatches(qc):
    """Paths of the converged references whose sha256 differs from
    bench-blender/refs/SHA256SUMS (bench-quality's metrics.reference_check)."""
    rc = (((qc or {}).get("metrics") or {}).get("reference_check")) or {}
    return [v.get("path", "?") for v in rc.values() if isinstance(v, dict) and v.get("matches") is False]


def self_distance_mismatch(bc, mc):
    """Cloth rows: why Blender's self-collision does not match ours (its
    `self_collision_settings.self_distance_min` against our
    `extra.self_radius`, within 1 %), or None when it matches or the row has
    no self-collision on either side."""
    be, me = ((bc or {}).get("extra") or {}), ((mc or {}).get("extra") or {})
    b_on, m_on = bool(be.get("self_collision")), me.get("self_radius") is not None
    if not b_on and not m_on:
        return None
    if b_on != m_on:
        return "self-collision is %s in Blender and %s in ours" % (
            "on" if b_on else "off", "on" if m_on else "off")
    bd = (be.get("self_collision_settings") or {}).get("self_distance_min")
    md = me.get("self_radius")
    if not isinstance(bd, (int, float)) or not isinstance(md, (int, float)) or md <= 0:
        return "self distance not recorded (Blender %r, ours %r)" % (bd, md)
    if abs(bd - md) > 0.01 * md:
        return "Blender's self distance %.6g m differs from ours %.6g m by more than 1 %%" % (bd, md)
    return None


def speed_cell(bt, mt, mc, qc, cm):
    """The speed-up cell of one row and how it counts: (text, kind), kind one of
    'counted' (in the geometric mean and tally), 'withheld' (no quality result),
    'unverified ref' (judged against a reference that does not match
    bench-blender/refs/SHA256SUMS, or with that file unreadable),
    'differs' / 'not judged' (verdict not in CLAIM_VERDICTS), 'board' (a board
    kind keeps it out), 'mismatch' (output counts differ) or 'none' (no time)."""
    if not (bt and mt):
        return "–", "none"
    q_ok = bool(qc) and qc.get("status") == "ok"
    if not q_ok:
        return "withheld", "withheld"
    s = bt / mt
    verdict = str(qc.get("verdict", ""))
    board = (mc or {}).get("board")
    rp = ref_problem(qc)
    if rp:
        # Policy: nothing judged against an unverified reference claims, raw rows included.
        return "(%.2fx, no claim: %s)" % (s, rp), "unverified ref"
    if board is not None and board not in BOARD_KINDS:
        return "(%.2fx, unknown board kind %r)" % (s, board), "board"
    if board == "no_blender_equivalent":
        return "(%.2fx, no Blender equivalent)" % s, "board"
    if board == "reference":
        return "(%.2fx, reference row)" % s, "board"
    if board == "coverage_caveat":
        return ("(%.2fx, speed claim shown separately: coverage accuracy worse than Blender, "
                "README Hair-card bake)" % s), "board"
    if board == "no_claim":
        return "(%.2fx, no claim: %s)" % (s, (mc or {}).get("board_note") or "see cases.json"), "board"
    if board in ("denoised_matched_psnr", "denoised_no_claim"):
        bias, agree = denoise_note(qc)
        if board == "denoised_no_claim":
            why = "the converged references disagree"
        elif agree is None:
            why = "references not compared in this run"
        elif agree < REFS_AGREE_MIN_DB:
            why = "references agree only %.1f dB" % agree
        elif verdict not in CLAIM_VERDICTS:
            why = "verdict %s" % (verdict or "missing")
        else:
            return "(%.2fx, denoised, matched PSNR vs Blender's converged reference; %s)" % (s, bias), "board"
        return "(%.2fx, denoised, no claim: %s; %s)" % (s, why, bias), "board"
    if verdict.startswith("differs") or verdict.startswith("worse"):
        return "(%.2fx, quality differs)" % s, "differs"
    if verdict not in CLAIM_VERDICTS:
        return "(%.2fx, not judged: %s)" % (s, verdict or "no verdict"), "not judged"
    if cm is False:
        return "(%.2fx)" % s, "mismatch"  # not comparable: different output
    return ("**%.2fx**" % s if s >= 2.0 else "%.2fx" % s), "counted"


def load_case_meta(paths=None):
    """name -> {board, board_note, denoise} from cases files (missing files are
    skipped); denoise is ours' effective setting (meshforge_params over op_params)."""
    here = os.path.dirname(os.path.abspath(__file__))
    paths = paths or [os.path.join(here, "cases.json"), os.path.join(here, "cases-bake.json")]
    meta = {}
    for p in paths:
        if not os.path.exists(p):
            continue
        with open(p) as f:
            doc = json.load(f)
        for c in (doc.get("cases", []) if isinstance(doc, dict) else doc):
            mk = {k: c[k] for k in ("board", "board_note") if k in c}
            d = case_denoise(c)
            if d is not None:
                mk["denoise"] = d
            meta.setdefault(c.get("name"), mk)
    return meta


def case_denoise(case):
    """Ours' denoise setting of a cases-file entry: meshforge_params' value if
    it has one, else op_params' (None when neither sets it)."""
    for k in ("meshforge_params", "op_params"):
        p = case.get(k) or {}
        if "denoise" in p:
            return p["denoise"]
    return None


def denoised(v):
    return isinstance(v, (int, float)) and not isinstance(v, bool) and v > 0


def is_denoised(case):
    """True when ours runs this cases-file entry with a denoise pass (denoise > 0)."""
    return denoised(case_denoise(case))


def fill_board_kinds(mcases, meta):
    """Board kinds (and the denoise setting) from the cases files where a
    meshforge result lacks them (results from a harness that did not copy
    them). A result's own `denoise` field wins over the cases files'. A
    denoised row without a board kind gets `denoised_matched_psnr`: it is
    never a plain row."""
    for n, mc in mcases.items():
        for k, v in (meta.get(n) or {}).items():
            if k not in mc:
                mc[k] = v
        if "board" not in mc and denoised(mc.get("denoise")):
            mc["board"] = "denoised_matched_psnr"


def load(path):
    with open(path) as f:
        doc = json.load(f)
    if not str(doc.get("schema", "")).startswith("meshforge-bench-results/"):
        sys.exit("%s: not a meshforge-bench-results file" % path)
    return doc


def fmt_ms(v):
    if v is None:
        return "–"
    if v >= 100:
        return "%.0f" % v
    if v >= 10:
        return "%.1f" % v
    return "%.3f" % v


def output_match(bc, mc):
    """Counts must match, except for cases that check closedness + volume
    (booleans: triangulations differ), where both must be closed and the
    volumes agree to 1e-3 relative."""
    be, me = (bc or {}).get("extra") or {}, (mc or {}).get("extra") or {}
    if "volume" in be and "volume" in me:
        vb, vm = be["volume"], me["volume"]
        return bool(be.get("closed")) and bool(me.get("closed")) and abs(vb - vm) <= 1e-3 * max(abs(vb), 1e-12)
    tol = (bc or {}).get("count_tolerance") or (mc or {}).get("count_tolerance")
    return counts_match(bc and bc.get("output_counts"), mc and mc.get("output_counts"), tol)


def counts_match(a, b, tol=None):
    """Exact match, or within the relative `count_tolerance` of the case
    (decimate: the two simplifiers stop a few triangles apart)."""
    if not a or not b:
        return None
    tol = tol or {}

    def ok(k):
        x, y = a.get(k), b.get(k)
        if k in tol and x is not None and y is not None:
            return abs(x - y) <= tol[k] * max(abs(x), abs(y), 1)
        return x == y
    return all(ok(k) for k in COUNT_KEYS)


def fmt_mb(kib):
    if kib is None:
        return "–"
    mb = kib / 1024.0
    if mb >= 100:
        return "%.0f" % mb
    if mb >= 10:
        return "%.1f" % mb
    return "%.2f" % mb


def mem_of(c):
    """(op extra KiB, absolute peak KiB, method) of a case's memory pass, or Nones."""
    m = (c or {}).get("mem") or {}
    if c is None or c.get("status") != "ok" or m.get("status") != "ok":
        return None, None, m.get("method") or m.get("error")
    return m.get("op_peak_extra_kib"), m.get("peak_kib"), m.get("method")


MEM_KIND_NOTE = {"unverified ref": "no claim: reference not verified", "withheld": "withheld", "differs": "quality differs", "not judged": "not judged",
                 "mismatch": "output differs", "none": "no time"}


def print_memory(names, bcases, mcases, kinds):
    """Memory table. A ratio reaches the geometric mean only when the row's
    speed cell counts (kinds[name] == 'counted'); every other row is bracketed
    with the same reason as its speed cell."""
    rows = []
    for n in names:
        mo, mp, mm = mem_of(mcases.get(n))
        bo, bp, bm = mem_of(bcases.get(n))
        rows.append((n, mo, bo, mp, bp, mm, bm))
    if not any(r[1] is not None or r[2] is not None for r in rows):
        return
    print("\n### Peak memory per op (untimed memory pass, fresh process per case, same run)\n")
    print("| case | ours MB | Blender MB | Blender/ours | ours peak MB | Blender peak MB |")
    print("|---|---:|---:|---:|---:|---:|")
    ratios = []
    methods = set()
    for n, mo, bo, mp, bp, mm, bm in rows:
        # Under 1 MiB the page-granular numbers are noise: no ratio.
        if mo is not None and bo is not None and max(mo, bo) >= 1024 and mo > 0 and bo > 0:
            r = bo / mo
            kind = kinds.get(n, "none")
            if kind == "board":
                rs = "(%.2fx, %s)" % (r, (mcases.get(n) or {}).get("board"))  # same rule as the speed table: out of the mean
            elif kind != "counted":
                rs = "(%.2fx, %s)" % (r, MEM_KIND_NOTE.get(kind, kind))
            else:
                ratios.append(r)
                rs = "**%.2fx**" % r if r >= 2.0 else "%.2fx" % r
        elif mo is not None and bo is not None and mo == 0 and bo >= 1024:
            rs = "ours 0"
        elif mo is not None and bo is not None and bo == 0 and mo >= 1024:
            rs = "Blender 0"
        else:
            rs = "–"
        methods.update(x for x in (mm, bm) if x)
        print("| %s | %s | %s | %s | %s | %s |" % (n, fmt_mb(mo), fmt_mb(bo), rs, fmt_mb(mp), fmt_mb(bp)))
    print()
    if ratios:
        geo = math.exp(sum(math.log(r) for r in ratios) / len(ratios))
        print("Geometric-mean memory ratio (Blender/ours) over %d cases with at least 1 MB on one side, neither side 0 "
              "and a counted speed row (judged, no board kind): **%.2fx**; "
              "%d of %d use less memory in meshforge." % (len(ratios), geo, sum(r > 1.0 for r in ratios), len(ratios)))
    print("MB = MiB. 'ours MB' / 'Blender MB': peak RSS during the op minus RSS just before it (the op's own memory, "
          "transients included); 'peak MB': the process's absolute peak during the op. Method: %s." % (
              ", ".join(sorted(methods)) or "–"))


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("dir", nargs="?", help="directory with blender.json and meshforge.json")
    ap.add_argument("--blender")
    ap.add_argument("--meshforge")
    ap.add_argument("--quality", help="quality.json from bench-quality (default: <dir>/quality.json)")
    ap.add_argument("--stat", choices=("min", "median", "mean"), default="median")
    ap.add_argument("--cases", action="append",
                    help="cases file(s) whose board kinds fill in when meshforge.json lacks them "
                         "(default: cases.json and cases-bake.json beside this script)")
    args = ap.parse_args(argv)

    bpath = args.blender or (args.dir and os.path.join(args.dir, "blender.json"))
    mpath = args.meshforge or (args.dir and os.path.join(args.dir, "meshforge.json"))
    if not bpath or not mpath:
        ap.error("give a directory, or both --blender and --meshforge")
    b, m = load(bpath), load(mpath)
    qpath = args.quality or (args.dir and os.path.join(args.dir, "quality.json"))
    qcases = {}
    qdoc = None
    if qpath and os.path.exists(qpath):
        with open(qpath) as f:
            qdoc = json.load(f)
        if not str(qdoc.get("schema", "")).startswith("meshforge-bench-quality/"):
            sys.exit("%s: not a meshforge-bench-quality file" % qpath)
        qcases = {c["name"]: c for c in qdoc.get("cases", [])}

    notes = []
    if b.get("node") != m.get("node"):
        notes.append("node differs: blender=%s meshforge=%s" % (b.get("node"), m.get("node")))
    if b.get("threads") != m.get("threads"):
        notes.append("threads differ: blender=%s meshforge=%s" % (b.get("threads"), m.get("threads")))
    if b.get("cases_sha256") and m.get("cases_sha256") and b["cases_sha256"] != m["cases_sha256"]:
        notes.append("cases.json differs between the two runs (sha256 mismatch)")
    if qdoc is None:
        notes.append("no quality.json (%s): every speed number is withheld" % qpath)
    elif qdoc.get("cases_sha256") and b.get("cases_sha256") and qdoc["cases_sha256"] != b["cases_sha256"]:
        notes.append("quality.json was made from a different cases.json (sha256 mismatch)")

    bcases = {c["name"]: c for c in b.get("cases", [])}
    mcases = {c["name"]: c for c in m.get("cases", [])}
    fill_board_kinds(mcases, load_case_meta(args.cases))
    names = list(bcases) + [n for n in mcases if n not in bcases]
    key = args.stat + "_ms"

    print("### meshforge vs Blender %s, node `%s`, %s threads (%s time)\n" % (
        b.get("tool_version", "?"), b.get("node", "?"), b.get("threads", "?"), args.stat))
    print("| case | ours ms | Blender ms | speed-up | counts match | quality checked | quality numbers | verdict | node | threads |")
    print("|---|---:|---:|---:|:---:|---|---|---|---|---:|")
    speedups = []
    kinds = {}
    mismatches = 0
    withheld = []
    quality_blocked = []
    unverified = []
    extra_rows = []
    for n in names:
        bc, mc = bcases.get(n), mcases.get(n)
        bt = bc.get(key) if bc and bc.get("status") == "ok" else None
        mt = mc.get(key) if mc and mc.get("status") == "ok" else None
        cm = output_match(bc, mc)
        qc = qcases.get(n)
        q_ok = bool(qc) and qc.get("status") == "ok"
        if q_ok:
            qcols = tuple(x.replace("|", "\\|") for x in (
                qc.get("checked", "?"), qc.get("summary", ""), "**%s**" % qc.get("verdict", "?")
                + ("" if not qc.get("notes") else ": " + "; ".join(qc["notes"]))))
        else:
            why = (qc or {}).get("error") or "no quality result"
            qcols = ("–", why, "–")
        if cm is False:
            mismatches += 1
        sp, kind = speed_cell(bt, mt, mc, qc, cm)
        kinds[n] = kind
        if kind == "withheld":
            withheld.append(n)
        elif kind == "counted":
            speedups.append(bt / mt)
        elif kind in ("differs", "not judged"):
            quality_blocked.append(n)
        elif kind == "unverified ref":
            unverified.append(n)
        cms = {True: "yes", False: "**no**", None: "–"}[cm]
        threads = (bc or mc).get("threads", b.get("threads"))
        times = (fmt_ms(mt), fmt_ms(bt)) if q_ok else ("withheld", "withheld")
        print("| %s | %s | %s | %s | %s | %s | %s | %s | %s | %s |" % (
            (n,) + times + (sp, cms) + qcols + (b.get("node", "?"), threads)))
        rep = mc.get("extra", {}).get("repeated_edits") if mc and mc.get("status") == "ok" else None
        if isinstance(rep, dict):
            rt = rep.get(key)
            # Same bracket rules as the main row; never in the mean.
            rsp, rkind = speed_cell(bt, rt, mc, qc, cm)
            if rkind == "counted":
                rsp = rsp.replace("**", "")
            print("| %s (repeated edits) | %s | %s | %s | %s | %s | %s | %s | %s | %s |" % (
                (n,) + ((fmt_ms(rt), fmt_ms(bt)) if q_ok else times) + (rsp, cms) + ("same as above", "same normals as above", qcols[2])
                + (b.get("node", "?"), threads)))
            extra_rows.append(n)

    print()
    if speedups:
        geo = math.exp(sum(math.log(s) for s in speedups) / len(speedups))
        print("Geometric-mean speed-up over %d cases: **%.2fx**; %d of %d at 2x or better." % (
            len(speedups), geo, sum(s >= 2.0 for s in speedups), len(speedups)))
    if extra_rows:
        print("Rows marked (repeated edits) reuse a topology index built once, untimed (the cached path for "
              "re-normalising one mesh after each edit); they are not counted above.")
    if mismatches:
        print("%d case(s) have different output counts; their speed-up is shown in brackets and left out of the mean." % mismatches)
    if quality_blocked:
        print("%d case(s) have a quality verdict other than %s (differs, unjudged or reported), so their speed is "
              "bracketed and left out of the mean: %s." % (
                  len(quality_blocked), " / ".join(CLAIM_VERDICTS), ", ".join(quality_blocked)))
    if unverified:
        print("%d case(s) were judged against a converged reference that refs/SHA256SUMS does not vouch for "
              "(sha differs, not listed, or the file unreadable), so their speed is bracketed and left out of the mean: %s." % (
                  len(unverified), ", ".join(unverified)))
    if withheld:
        print("No quality result for %d case(s), so their speed is withheld and left out of the mean: %s." % (
            len(withheld), ", ".join(withheld)))
    if qdoc:
        verdicts = {}
        for n in names:
            qc = qcases.get(n)
            if qc and qc.get("status") == "ok":
                verdicts[qc.get("verdict")] = verdicts.get(qc.get("verdict"), 0) + 1
        print("Quality verdicts (ours vs Blender, same run): %s." % ", ".join(
            "%d %s" % (c, v) for v, c in sorted(verdicts.items())))
    print_memory(names, bcases, mcases, kinds)
    st = b.get("startup_ms")
    if st:
        print("Blender start-up (not included above): median %.0f ms." % st["median_ms"])
    for n in names:
        for path in ref_mismatches(qcases.get(n)):
            notes.append("%s: ref sha differs from refs/SHA256SUMS (%s), so the row makes no claim; commit the rebuilt references' sums (bench-blender/refs/README.md)" % (n, path))
        for path in ref_unlisted(qcases.get(n)):
            notes.append("%s: reference %s comes from $MESHFORGE_BENCH_REFS and is not listed in refs/SHA256SUMS, so the row makes no claim; list its sum (bench-blender/refs/README.md)" % (n, path))
        if (((((qcases.get(n) or {}).get("metrics") or {}).get("reference_check") or {}).get("sums")) or {}).get("status") == "missing":
            notes.append("%s: refs/SHA256SUMS was not readable when judged, so the row makes no claim" % n)
    self_bad = []
    for n in names:
        why = self_distance_mismatch(bcases.get(n), mcases.get(n))
        if why:
            self_bad.append(n)
            notes.append("%s: %s, so the two cloths are not like for like" % (n, why))
    for note in notes:
        print("WARNING: " + note)
    return 1 if withheld or qdoc is None or self_bad else 0


if __name__ == "__main__":
    sys.exit(main())
